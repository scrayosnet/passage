use crate::ProtocolVersion;
use crate::wire::{Property, Reader, WireError, WireResult, Writer};
use bytestring::ByteString;
use fastnbt::{DeOpts, SerOpts, Value};
use serde_json::{Map, Value as Json};
use std::collections::HashMap;
use std::io::Cursor;
use std::mem::discriminant;

/// The tag byte of a `TAG_String`, which is the shape a plain text component takes on the wire.
const TAG_STRING: u8 = 0x08;

/// The maximum length of a `TAG_String` payload, which carries a `u16` length prefix.
const TAG_STRING_LIMIT: usize = u16::MAX as usize;

/// A network NBT value: a tag byte followed by the value, with no name on the root compound.
///
/// The value is read by walking it, so an NBT field does not have to be the last one in a packet --
/// registry entries and dialogs carry theirs in the middle of an array.
#[derive(Debug, Clone, PartialEq)]
pub struct Nbt(pub Value);

impl Property for Nbt {
    const NAME: &'static str = "nbt";

    fn decode(r: &mut Reader, _: ProtocolVersion, field: &'static str) -> WireResult<Self> {
        // The NBT codec reads exactly the bytes the value occupies and nothing beyond it, so the
        // cursor's position is how far the field reached into the payload.
        let mut cursor = Cursor::new(r.peek_rest());
        let value: Value = fastnbt::from_reader_with_opts(&mut cursor, DeOpts::network_nbt())
            .map_err(|err| WireError::Nbt {
                field,
                message: err.to_string(),
            })?;
        // `position` is bounded by the slice it read from, so the cast cannot lose anything.
        r.skip(field, cursor.position() as usize)?;
        Ok(Self(value))
    }

    fn encode(
        &self,
        w: &mut Writer<'_>,
        _: ProtocolVersion,
        field: &'static str,
    ) -> WireResult<()> {
        let bytes =
            fastnbt::to_bytes_with_opts(&self.0, SerOpts::network_nbt()).map_err(|err| {
                WireError::Nbt {
                    field,
                    message: err.to_string(),
                }
            })?;
        w.raw(&bytes);
        Ok(())
    }
}

/// Parses `text` as the JSON of a formatted component, or returns `None` if it is literal text.
///
/// Broken JSON counts as literal text: a message that is shown raw still tells the player more than
/// a connection that ends without one.
pub(crate) fn parse_component(text: &str) -> Option<Map<String, Json>> {
    text.trim_start()
        .starts_with(['{', '['])
        .then(|| serde_json::from_str(text).ok())
        .flatten()
        .and_then(to_object)
}

/// Turns a component into its object form. The first component of a list is the parent of the others,
/// which is how the client reads it.
fn to_object(json: Json) -> Option<Map<String, Json>> {
    match json {
        Json::Object(fields) => Some(fields),
        Json::String(text) => Some(Map::from_iter([("text".to_owned(), text.into())])),
        Json::Array(components) => {
            let mut components = components.into_iter();
            let mut parent = to_object(components.next()?)?;
            let children = components
                .map(|child| to_object(child).map(Json::Object))
                .collect::<Option<Vec<_>>>()?;
            if !children.is_empty() {
                let extra = parent.entry("extra").or_insert_with(|| Json::Array(vec![]));
                extra.as_array_mut()?.extend(children);
            }
            Some(parent)
        }
        _ => None,
    }
}

/// Converts JSON to the NBT the client reads a component from. `null` has no counterpart in NBT, so
/// it is left out.
fn to_nbt(json: Json) -> Option<Value> {
    Some(match json {
        Json::Null => return None,
        Json::Bool(value) => Value::Byte(value.into()),
        Json::Number(value) => match value.as_i64() {
            Some(value) => i32::try_from(value).map_or(Value::Long(value), Value::Int),
            None => Value::Double(value.as_f64()?),
        },
        Json::String(value) => Value::String(value),
        Json::Array(values) => Value::List(to_nbt_list(values)),
        Json::Object(values) => Value::Compound(to_nbt_compound(values)),
    })
}

/// Converts the fields of a JSON object to NBT.
fn to_nbt_compound(values: Map<String, Json>) -> HashMap<String, Value> {
    values
        .into_iter()
        .filter_map(|(key, value)| Some((key, to_nbt(value)?)))
        .collect()
}

/// Converts a JSON array to NBT. All elements of an NBT list share one type, so mixed numbers become
/// doubles, and any other mix becomes a list of components.
fn to_nbt_list(values: Vec<Json>) -> Vec<Value> {
    let numeric = values.iter().all(Json::is_number);
    let values: Vec<Value> = values.into_iter().filter_map(to_nbt).collect();
    if values
        .windows(2)
        .all(|pair| discriminant(&pair[0]) == discriminant(&pair[1]))
    {
        return values;
    }

    values
        .into_iter()
        .map(|value| match value {
            Value::Int(value) if numeric => Value::Double(value.into()),
            Value::Long(value) if numeric => Value::Double(value as f64),
            Value::Double(_) if numeric => value,
            Value::Compound(_) => value,
            Value::List(_) => Value::Compound(HashMap::from([
                ("text".to_owned(), Value::String(String::new())),
                ("extra".to_owned(), value),
            ])),
            Value::String(text) => literal(text),
            Value::Byte(value) => literal((value != 0).to_string()),
            Value::Int(value) => literal(value.to_string()),
            Value::Long(value) => literal(value.to_string()),
            Value::Double(value) => literal(value.to_string()),
            // `to_nbt` produces nothing else.
            value => value,
        })
        .collect()
}

/// A component that shows `text` and nothing else.
fn literal(text: String) -> Value {
    Value::Compound(HashMap::from([("text".to_owned(), Value::String(text))]))
}

/// A chat component, held as the JSON the rest of the world speaks.
///
/// On the wire it is NBT (from 1.20.3 on), in one of two shapes: a bare `TAG_String` for a literal
/// piece of text, and a compound for anything with formatting. A value that is not a JSON object is
/// written as the former and read back as itself; everything else round trips through JSON.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TextComponent(pub ByteString);

impl TextComponent {
    /// Creates a component from literal text, which is written as a bare `TAG_String`.
    #[must_use]
    pub fn text(text: impl Into<ByteString>) -> Self {
        Self(text.into())
    }
}

impl From<&str> for TextComponent {
    fn from(text: &str) -> Self {
        Self::text(text)
    }
}

impl From<String> for TextComponent {
    fn from(text: String) -> Self {
        Self(text.into())
    }
}

impl From<ByteString> for TextComponent {
    fn from(text: ByteString) -> Self {
        Self(text)
    }
}

impl Property for TextComponent {
    const NAME: &'static str = "text_component";

    fn decode(r: &mut Reader, version: ProtocolVersion, field: &'static str) -> WireResult<Self> {
        if r.peek_rest().first() != Some(&TAG_STRING) {
            let Nbt(value) = Nbt::decode(r, version, field)?;
            let json = serde_json::to_string(&value).map_err(|err| WireError::Nbt {
                field,
                message: err.to_string(),
            })?;
            return Ok(Self(json.into()));
        }

        // A literal component is short-cut rather than walked, because it is the one the router
        // sends for every disconnect reason it writes itself. The text is cut from the frame, so a
        // reason that arrives is as cheap as one we wrote.
        r.u8(field)?;
        let length = r.u16(field)? as usize;
        let bytes = r.take(field, length)?;
        ByteString::try_from(bytes)
            .map(Self)
            .map_err(|_| WireError::Utf8 { field })
    }

    fn encode(
        &self,
        w: &mut Writer<'_>,
        version: ProtocolVersion,
        field: &'static str,
    ) -> WireResult<()> {
        if let Some(component) = parse_component(&self.0) {
            return Nbt(Value::Compound(to_nbt_compound(component))).encode(w, version, field);
        }

        let bytes = self.0.as_bytes();
        // What takes four bytes takes six in NBT, and NUL takes two.
        let wide = bytes.iter().filter(|byte| **byte >= 0xF0).count();
        let nul = bytes.iter().filter(|byte| **byte == 0).count();
        let length = bytes.len() + 2 * wide + nul;
        if length > TAG_STRING_LIMIT {
            return Err(WireError::LengthLimit {
                field,
                limit: TAG_STRING_LIMIT,
                actual: length,
            });
        }
        // Anything else than ordinary UTF-8 is left to the NBT encoder.
        if length != bytes.len() {
            return Nbt(literal(self.0.to_string())).encode(w, version, field);
        }
        w.u8(TAG_STRING);
        // Bounded by the check above, so the cast is lossless.
        w.u16(bytes.len() as u16);
        w.raw(bytes);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::{Bytes, BytesMut};

    /// Round trips a property through the writer and the reader it will meet.
    fn round_trip<T: Property + std::fmt::Debug>(value: &T) -> T {
        let mut buf = BytesMut::new();
        value
            .encode(
                &mut Writer::new(&mut buf),
                ProtocolVersion::UNKNOWN,
                "value",
            )
            .expect("encodes");
        let mut r = Reader::new(buf.clone().freeze());
        let decoded = T::decode(&mut r, ProtocolVersion::UNKNOWN, "value").expect("decodes");
        r.finish("Test").expect("consumes the whole payload");
        decoded
    }

    #[test]
    fn literal_text_is_a_bare_tag_string() {
        let component = TextComponent::text("Server full");
        let mut buf = BytesMut::new();
        component
            .encode(
                &mut Writer::new(&mut buf),
                ProtocolVersion::UNKNOWN,
                "reason",
            )
            .expect("encodes");
        // A tag byte, a `u16` length and the text: the shortest disconnect reason there is.
        assert_eq!(&buf[..3], &[TAG_STRING, 0x00, 0x0B]);
        assert_eq!(round_trip(&component), component);
    }

    #[test]
    fn a_formatted_component_round_trips_through_json() {
        let component = TextComponent(r#"{"text":"Server full"}"#.into());
        let decoded = round_trip(&component);
        // The compound is not ordered, so the JSON is compared by value rather than by text.
        let expected: serde_json::Value = serde_json::from_str(&component.0).expect("is JSON");
        let actual: serde_json::Value = serde_json::from_str(&decoded.0).expect("is JSON");
        assert_eq!(actual, expected);
    }

    /// Encodes a component the way a disconnect does, and hands back the NBT the client reads.
    fn encoded(json: &str) -> Value {
        let mut buf = BytesMut::new();
        TextComponent::text(json)
            .encode(
                &mut Writer::new(&mut buf),
                ProtocolVersion::UNKNOWN,
                "reason",
            )
            .expect("encodes");
        let mut r = Reader::new(buf.freeze());
        let Nbt(value) = Nbt::decode(&mut r, ProtocolVersion::UNKNOWN, "reason").expect("decodes");
        r.finish("Test").expect("consumes the whole payload");
        value
    }

    /// The field `key` of a compound.
    fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
        let Value::Compound(fields) = value else {
            panic!("{value:?} is not a compound");
        };
        fields.get(key).expect("the field exists")
    }

    #[test]
    fn booleans_and_numbers_keep_their_meaning() {
        let value = encoded(
            r#"{"text":"Hi","bold":true,"italic":false,"color":null,"n":7,"big":5000000000,"f":0.5}"#,
        );
        assert_eq!(field(&value, "bold"), &Value::Byte(1));
        assert_eq!(field(&value, "italic"), &Value::Byte(0));
        assert_eq!(field(&value, "n"), &Value::Int(7));
        assert_eq!(field(&value, "big"), &Value::Long(5_000_000_000));
        assert_eq!(field(&value, "f"), &Value::Double(0.5));
        let Value::Compound(fields) = &value else {
            unreachable!("checked above");
        };
        assert!(!fields.contains_key("color"), "NBT has no null");
    }

    #[test]
    fn a_mixed_list_becomes_a_list_of_components() {
        let value = encoded(r#"{"text":"","extra":["a",{"text":"b","bold":true},3,true,["c"]]}"#);
        let Value::List(extra) = field(&value, "extra") else {
            panic!("extra is a list");
        };
        assert_eq!(field(&extra[0], "text"), &Value::String("a".to_owned()));
        assert_eq!(field(&extra[1], "bold"), &Value::Byte(1));
        assert_eq!(field(&extra[2], "text"), &Value::String("3".to_owned()));
        assert_eq!(field(&extra[3], "text"), &Value::String("true".to_owned()));
        assert_eq!(
            field(&extra[4], "extra"),
            &Value::List(vec![Value::String("c".to_owned())])
        );
    }

    #[test]
    fn a_list_of_mixed_numbers_stays_numeric() {
        let value = encoded(r#"{"text":"","shadow_color":[1,0.5,0,1]}"#);
        assert_eq!(
            field(&value, "shadow_color"),
            &Value::List([1.0, 0.5, 0.0, 1.0].map(Value::Double).to_vec()),
        );
    }

    #[test]
    fn an_emoji_is_written_the_way_java_reads_it() {
        let component = TextComponent::text("hi \u{1F600}");
        let mut buf = BytesMut::new();
        component
            .encode(
                &mut Writer::new(&mut buf),
                ProtocolVersion::UNKNOWN,
                "reason",
            )
            .expect("encodes");
        // Two surrogates of three bytes each, instead of the four bytes of UTF-8.
        assert_eq!(
            &buf[..],
            b"\x0A\x08\x00\x04text\x00\x09hi \xED\xA0\xBD\xED\xB8\x80\x00",
        );
    }

    #[test]
    fn text_that_grows_beyond_the_limit_is_refused() {
        // In NBT, an emoji takes six bytes instead of four, and NUL takes two instead of one.
        for (character, size) in [("\u{1F600}", 6), ("\0", 2)] {
            let most = TAG_STRING_LIMIT / size;
            for (count, fits) in [(most, true), (most + 1, false)] {
                let mut buf = BytesMut::new();
                let result = TextComponent::text(character.repeat(count)).encode(
                    &mut Writer::new(&mut buf),
                    ProtocolVersion::UNKNOWN,
                    "reason",
                );
                assert_eq!(result.is_ok(), fits, "{count} times {character:?}");
            }
        }
    }

    #[test]
    fn a_list_of_components_belongs_to_its_first() {
        let value = encoded("\n[{\"text\":\"a\",\"bold\":true},\"b\",[\"c\",\"d\"]]");
        assert_eq!(field(&value, "text"), &Value::String("a".to_owned()));
        assert_eq!(field(&value, "bold"), &Value::Byte(1));
        let Value::List(extra) = field(&value, "extra") else {
            panic!("extra is a list");
        };
        assert_eq!(extra[0], literal("b".to_owned()));
        assert_eq!(field(&extra[1], "text"), &Value::String("c".to_owned()));
        assert_eq!(
            field(&extra[1], "extra"),
            &Value::List(vec![literal("d".to_owned())])
        );
    }

    #[test]
    fn what_is_no_component_is_shown_as_it_is() {
        for text in [
            r#"{"text":"unfinished"#,
            "[Server] full",
            "[]",
            "[1]",
            " hi",
        ] {
            let component = TextComponent::text(text);
            assert_eq!(round_trip(&component), component);
        }
    }

    #[test]
    fn an_nbt_value_reads_only_its_own_bytes() {
        // The field that made this worth walking: a component in the middle of a packet, with
        // another field behind it.
        let mut buf = BytesMut::new();
        let mut w = Writer::new(&mut buf);
        TextComponent::text("label")
            .encode(&mut w, ProtocolVersion::UNKNOWN, "label")
            .expect("encodes");
        w.string("url", "https://justchunks.net").expect("encodes");

        let mut r = Reader::new(buf.clone().freeze());
        let label: TextComponent = r
            .property(ProtocolVersion::UNKNOWN, "label")
            .expect("decodes");
        assert_eq!(label, TextComponent::text("label"));
        assert_eq!(
            r.string("url", 255).expect("decodes"),
            "https://justchunks.net"
        );
        r.finish("Test").expect("consumes the whole payload");
    }

    #[test]
    fn a_payload_that_is_not_nbt_names_the_field_it_broke() {
        // 0x7F is not a tag, so the walk fails before it allocates anything.
        let err = Nbt::decode(
            &mut Reader::new(Bytes::from_static(&[0x7F, 0x00])),
            ProtocolVersion::UNKNOWN,
            "dialog",
        )
        .expect_err("must reject");
        assert!(
            matches!(
                err,
                WireError::Nbt {
                    field: "dialog",
                    ..
                }
            ),
            "{err}"
        );
    }
}
