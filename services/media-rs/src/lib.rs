//! The media protocol's types, shared by the service's modules.

#[allow(clippy::result_large_err)]
pub mod proto {
    tonic::include_proto!("mint.media.v1");
}
