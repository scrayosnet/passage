/// The wire policy options.
///
/// It configures and limits the reader and writer to reject obviously invalid encodings.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Maximum length of a single received frame, excluding the length prefix. It also bounds every
    /// field transitively: no field can be longer than the frame that carries it.
    pub max_frame_len: usize,

    /// Maximum length of a single sent frame, excluding the length prefix.
    ///
    /// Separate from [`max_frame_len`](Options::max_frame_len), because that one protects against
    /// the peer and may be far smaller than what we legitimately send, such as a favicon.
    pub max_sent_frame_len: usize,

    /// Whether non-canonical (overlong) `VarInt`/`VarLong` encodings are rejected.
    ///
    /// Vanilla clients always encode minimally. Rejecting overlong forms removes a
    /// parser-differential surface, at the cost of being stricter than the reference
    /// implementation -- hence the switch.
    pub strict_varints: bool,
}

/// The longest frame the protocol allows: the length prefix may not exceed three bytes.
pub const PROTOCOL_MAX_FRAME_LEN: usize = (1 << 21) - 1;

impl Default for Options {
    fn default() -> Self {
        Self {
            max_frame_len: 32 * 1024,
            max_sent_frame_len: PROTOCOL_MAX_FRAME_LEN,
            strict_varints: true,
        }
    }
}

impl Options {
    /// Creates new permissive `Options`, allowing non-canonical (overlong) `VarInt`/`VarLong` encodings
    /// and not limiting the frame length. In general, the default options should be used.
    #[must_use]
    pub fn permissive() -> Self {
        Self {
            max_frame_len: usize::MAX,
            max_sent_frame_len: PROTOCOL_MAX_FRAME_LEN,
            strict_varints: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_frame_limit_holds_a_status_response_with_a_favicon() {
        // The regression an 8 KiB default caused: a 64x64 favicon is base64 of a PNG that runs to
        // several kilobytes, and refusing it would have been our own error for content the client
        // asks for by default. The vanilla client caps that JSON at 32 767 characters.
        assert!(Options::default().max_frame_len >= 32 * 1024);
        assert!(Options::default().strict_varints);
    }

    #[test]
    fn permissive_options_are_permissive_in_both_respects() {
        let options = Options::permissive();
        assert_eq!(options.max_frame_len, usize::MAX);
        assert!(!options.strict_varints);
    }
}
