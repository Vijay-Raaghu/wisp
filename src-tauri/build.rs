fn main() {
    build_tap();
    tauri_build::build()
}

/// Compile tap/wisp_tap.cpp (the taskbar add-on Wisp loads into Explorer)
/// with MSVC into OUT_DIR; dock.rs embeds the DLL with include_bytes!.
fn build_tap() {
    use std::path::PathBuf;
    use std::process::Command;

    let src = PathBuf::from("tap/wisp_tap.cpp");
    println!("cargo:rerun-if-changed={}", src.display());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let target = std::env::var("TARGET").unwrap();
    let tool = cc::windows_registry::find_tool(&target, "cl.exe")
        .expect("MSVC (cl.exe) not found: install Visual Studio Build Tools with the C++ workload");

    let mut cmd: Command = tool.to_command();
    // C++/WinRT headers ship with the Windows SDK but aren't on the default include path.
    if let Some(dir) = cppwinrt_include(&tool) {
        cmd.arg(format!("/I{}", dir.display()));
    }
    cmd.args([
        "/nologo", "/std:c++20", "/EHsc", "/O2", "/MT", "/W3", "/permissive-",
        "/DWIN32_LEAN_AND_MEAN", "/DNOMINMAX", "/LD",
        // Same source = same bytes (no build time inside). The add-on is told
        // apart by its content, so without this every Wisp update looked like
        // a new one that Explorer had to swap in.
        "/Brepro",
    ])
    .arg(&src)
    .arg(format!("/Fo{}\\", out.display()))
    .arg(format!("/Fe{}", out.join("wisp_tap.dll").display()))
    .args(["/link", "/NOLOGO", "/Brepro"]);

    let result = cmd.output().expect("failed to run cl.exe");
    if !result.status.success() {
        panic!(
            "building wisp_tap.dll failed:\n{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

/// <Windows Kits>\Include\<version>\cppwinrt, using the SDK version MSVC was set up with.
fn cppwinrt_include(tool: &cc::Tool) -> Option<std::path::PathBuf> {
    let (_, include) = tool.get_envs().find(|(k, _)| k.eq_ignore_ascii_case("INCLUDE"))?;
    std::env::split_paths(include).find_map(|p| {
        let um = p.file_name()? == "um";
        let dir = p.parent()?.join("cppwinrt");
        (um && dir.is_dir()).then_some(dir)
    })
}
