use std::path::PathBuf;
use std::process::Command;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="LivelyDreams.Engine" type="win32"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <!-- Windows 10 and Windows 11 (required for child WS_EX_LAYERED under Progman!) -->
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
      <!-- Windows 8.1 -->
      <supportedOS Id="{1f676c76-80e1-4239-95bb-83d0f6d0da78}"/>
      <!-- Windows 8 -->
      <supportedOS Id="{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
</assembly>
"#;

fn main() {
    embed_windows_resources(
        "LivelyDreams",
        "LivelyDreams Background Engine",
        "LivelyDreamsEngine",
        "LivelyDreamsEngine.exe",
    );
}

fn embed_windows_resources(product: &str, description: &str, internal: &str, original: &str) {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico_path = manifest_dir.join("../../assets/icons/app.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let manifest_path = out_dir.join("livelydreams.manifest");
    let rc_path = out_dir.join("livelydreams.rc");
    let res_path = out_dir.join("livelydreams.res");
    std::fs::write(&manifest_path, MANIFEST).expect("write manifest");

    let icon_names = ["aurora", "ocean", "emerald", "sunset", "synthwave", "obsidian"];
    let mut icon_line = String::new();
    for (idx, name) in icon_names.iter().enumerate() {
        let p = manifest_dir.join(format!("../../assets/icons/themes/{name}.ico"));
        println!("cargo:rerun-if-changed={}", p.display());
        let chosen = if p.is_file() {
            Some(p)
        } else if idx == 0 && ico_path.is_file() {
            Some(ico_path.clone())
        } else {
            None
        };
        if let Some(ip) = chosen {
            icon_line.push_str(&format!(
                "{} ICON \"{}\"\n",
                idx + 1,
                ip.display().to_string().replace('\\', "/")
            ));
        }
    }
    let manifest_escaped = manifest_path.display().to_string().replace('\\', "/");
    let ver = env!("CARGO_PKG_VERSION");
    let ver_csv = version_to_csv(ver);

    let rc = format!(
        r#"{icon_line}1 24 "{manifest_escaped}"
1 VERSIONINFO
FILEVERSION {ver_csv}
PRODUCTVERSION {ver_csv}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "ProductName", "{product}\0"
      VALUE "FileDescription", "{description}\0"
      VALUE "InternalName", "{internal}\0"
      VALUE "OriginalFilename", "{original}\0"
      VALUE "FileVersion", "{ver}\0"
      VALUE "ProductVersion", "{ver}\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    std::fs::write(&rc_path, rc).expect("write .rc");

    for tool in ["rc.exe", "llvm-rc.exe"] {
        let mut cmd = Command::new(tool);
        if tool == "llvm-rc.exe" {
            cmd.arg(format!("/fo{}", res_path.display())).arg(&rc_path);
        } else {
            cmd.arg("/nologo").arg("/fo").arg(&res_path).arg(&rc_path);
        }
        if let Ok(status) = cmd.status() {
            if status.success() && res_path.is_file() {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
                return;
            }
        }
    }
    panic!("Neither rc.exe nor llvm-rc.exe succeeded compiling Windows resources");
}

fn version_to_csv(ver: &str) -> String {
    let mut parts: Vec<u16> = ver
        .split('.')
        .take(4)
        .map(|s| s.split('-').next().unwrap_or("0").parse::<u16>().unwrap_or(0))
        .collect();
    while parts.len() < 4 {
        parts.push(0);
    }
    format!("{},{},{},{}", parts[0], parts[1], parts[2], parts[3])
}
