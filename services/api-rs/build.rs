fn main() -> Result<(), Box<dyn std::error::Error>> {
    std::env::set_var("PROTOC", protoc_bin_vendored::protoc_bin_path()?);
    tonic_build::compile_protos("../media-rs/proto/media.proto")?;
    println!("cargo:rerun-if-changed=../media-rs/proto/media.proto");
    Ok(())
}
