fn main() {
    // 按「目标」平台判断（交叉编译时宿主与目标不同）
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/rustcsv.rc");
        println!("cargo:rerun-if-changed=assets/icon.ico");
        embed_resource::compile("assets/rustcsv.rc", embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
}
