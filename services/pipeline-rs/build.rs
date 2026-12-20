fn main() -> Result<(), Box<dyn std::error::Error>> {
    std::env::set_var("PROTOC", protoc_bin_vendored::protoc_bin_path()?);
    tonic_build::configure()
        .build_server(true)
        .compile_protos(&["../media-rs/proto/media.proto"], &["../media-rs/proto"])?;
    println!("cargo:rerun-if-changed=../media-rs/proto/media.proto");
    Ok(())
}
