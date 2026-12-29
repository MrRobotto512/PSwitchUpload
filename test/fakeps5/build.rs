fn main() {
    let up = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../ps5upload");
    cc::Build::new()
        .file("src/table.c")
        // Players 2 to 4: the helper's own controller code.
        .file(up.join("payload/src/vpad.c"))
        .include(up.join("third_party/ava1/c"))
        .include(up.join("third_party/ava1/c/gen"))
        .include(up.join("third_party/ava1/c/third_party/monocypher"))
        .include(up.join("payload/gen"))
        .include(up.join("payload/include"))
        .compile("fakeps5table");
    println!("cargo:rustc-link-arg=-Wl,--wrap=ava1_server_start");
    println!("cargo:rerun-if-changed=src/table.c");
    println!("cargo:rerun-if-changed={}", up.join("payload/src/vpad.c").display());
}
