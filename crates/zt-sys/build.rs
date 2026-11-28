// 编译 libzerotiercore 静态库并生成 bindgen 绑定。
// 源码由 scripts/bootstrap.sh 拉取(不入库)；此处校验版本戳防错版编译。
use std::{fs, path::PathBuf};

const ZT_VERSION: &str = "1.16.2";

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.parent().unwrap().parent().unwrap().to_path_buf();
    let core = root.join("Core");
    let stamp = core.join(".fetched-tag");

    match fs::read_to_string(&stamp) {
        Ok(v) if v.trim() == ZT_VERSION => {}
        _ => panic!(
            "ZeroTier 核心 {ZT_VERSION} 未就绪:先执行 ./scripts/bootstrap.sh(见 Core/.fetched-tag)"
        ),
    }

    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        .define("ZT_NO_PEER_METRICS", None)
        // SDK 形态编译:唯一实质差异是 ZT_PEER_ACTIVITY_TIMEOUT 500s→30s。
        // 我们是嵌入式 SDK(自驱动后台任务),peer 死亡后 500s 才逐出会让
        // 「已知但无路径」的 peer 成黑洞——对端重启后要等 8 分钟才重新
        // WHOIS;30s(官方移动 SDK 同款语义)让死 peer 及时落缓存(端点
        // 由 state.rs 的合并逻辑保住)后被逐出,后续流量立即走缓存 HELLO
        // +WHOIS 双路重发现
        .define("ZT_SDK", None)
        // Windows:windows.h 的 min/max 宏与核心源码 std::min/std::max 冲突
        // (官方 Windows 工程同款处理);非 Windows 平台该宏无引用、零影响
        .define("NOMINMAX", None)
        // MSVC 下不定义 ZT_EXPORT 时,ZeroTierOne.h 会 #pragma comment(lib,
        // "ZeroTierOne_x64.lib") 强制链接官方 DLL 导入库,静态编译据此链接失败
        // (LNK1104);定义为导出方编译即跳过该 pragma。非 MSVC 分支本就不看此宏
        .define("ZT_EXPORT", None)
        .warnings(false);
    // Windows/clang-cl:AES_aesni.cpp 的 SSSE3/AES-NI/PCLMUL 内联函数需显式开
    // feature(MSVC 对内联函数不做 feature 检查,flag_if_supported 探测失败自动跳过;
    // 仅 Windows 目标加,mac/linux 构建零影响)
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        build.flag_if_supported("-mssse3").flag_if_supported("-msse4.1")
            .flag_if_supported("-maes").flag_if_supported("-mpclmul");
        // OSUtils.cpp 的 SHGetFolderPathA 在 shell32 导入库;仅 Windows 目标
        println!("cargo:rustc-link-lib=dylib=shell32");
    }
    build
        .include(core.join("include"))
        .include(core.join("node"))
        .include(core.join("osdep"))
        .include(core.join("ext"))
        .include(core.join("ext/prometheus-cpp-lite-1.0/core/include"))
        .include(core.join("ext/prometheus-cpp-lite-1.0/simpleapi/include"))
        .file(core.join("osdep/OSUtils.cpp"));
    for e in fs::read_dir(core.join("node")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().and_then(|s| s.to_str()) == Some("cpp") {
            build.file(p);
        }
    }
    build.compile("zerotiercore");

    let bindings = bindgen::Builder::default()
        .header(core.join("include/ZeroTierOne.h").to_str().unwrap())
        // 头文件结构体内直接用裸 bool,是按 C++ 语义消费的,须以 C++ 解析
        .clang_args(&["-x", "c++", "-std=c++17"])
        .layout_tests(false)
        .generate_comments(false)
        .generate()
        .expect("bindgen ZeroTierOne.h 失败");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    bindings
        .write_to_file(out.join("bindings.rs"))
        .expect("写 bindings.rs 失败");

    println!("cargo:rerun-if-changed={}", core.join(".fetched-tag").display());
}
