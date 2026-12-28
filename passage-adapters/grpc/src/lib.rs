//! This crate provides gRPC interfaces for all adapters. These are primarily interesting for cases
//! in which Passage should provide some functionality that goes beyond the core scope. In general,
//! Passage should directly provide the building blocks for configuring it to every need. However,
//! in cases where a personalized functionality has to be provided, Passage provides two options:
//! - Firstly, writing custom adapters and building Passage from source with these or
//! - Secondly, using the gRPC interfaces provided by this crate to connect external services.
//!
//! The corresponding `.proto` files are located in the `/proto/adapter` directory. The gRPC adapters
//! are able to provide custom metadata for each found target. Service providers have to make sure to
//! follow the metadata convention for the best interoperability between (discovery action) adapters.
//!
//! When passing results, some adapters allow for rejecting the request and providing a reason language
//! key. This key is passed to the localization adapter to show users an appropriate error message.
//! It is, however, intended for external service adapters to be able to directly pass their message
//! in as the key.

pub mod authentication_adapter;
pub mod discovery_action_adapter;
pub mod discovery_adapter;
pub mod error;
pub mod localization_adapter;
mod proto;
pub mod status_adapter;

use passage_adapters::AdapterError;
use tonic::transport::{Channel, Endpoint};

/// Turns `address` into the endpoint an adapter connects to.
///
/// TLS is not supported. Schemes that ask for it are refused, because tonic would connect without
/// encryption.
fn endpoint<D>(adapter_type: &'static str, address: D) -> Result<Endpoint, AdapterError>
where
    D: TryInto<Endpoint>,
    D::Error: Into<tonic::codegen::StdError>,
{
    let failed = |cause| AdapterError::FailedInitialization {
        adapter_type,
        cause,
    };
    let endpoint = address.try_into().map_err(|err| failed(err.into()))?;
    let scheme = endpoint.uri().scheme_str().unwrap_or_default();
    if ["https", "grpcs"].contains(&scheme.to_ascii_lowercase().as_str()) {
        return Err(failed("TLS is not supported, use http:// instead".into()));
    }
    Ok(endpoint)
}

/// Connects an adapter to the gRPC service at `address`.
async fn connect<D>(adapter_type: &'static str, address: D) -> Result<Channel, AdapterError>
where
    D: TryInto<Endpoint>,
    D::Error: Into<tonic::codegen::StdError>,
{
    endpoint(adapter_type, address)?
        .connect()
        .await
        .map_err(|err| AdapterError::FailedInitialization {
            adapter_type,
            cause: err.into(),
        })
}

// reexport errors and adapters
pub use authentication_adapter::GrpcAuthenticationAdapter;
pub use discovery_action_adapter::GrpcDiscoveryActionAdapter;
pub use discovery_adapter::GrpcDiscoveryAdapter;
#[allow(unused_imports)]
pub use error::*;
pub use localization_adapter::GrpcLocalizationAdapter;
pub use status_adapter::GrpcStatusAdapter;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_encrypted_address_is_refused_instead_of_connecting_in_the_clear() {
        assert!(endpoint("test", "http://localhost:50051").is_ok());
        for address in [
            "https://localhost:50051",
            "HTTPS://localhost:50051",
            "grpcs://localhost:50051",
            "GRPCS://localhost:50051",
        ] {
            let err = endpoint("test", address).expect_err("must refuse");
            assert!(matches!(err, AdapterError::FailedInitialization { .. }));
        }
    }
}
