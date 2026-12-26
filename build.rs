/// Also gives the window below today's look instead of the one from Windows 95.
const MANIFEST: &str = r#"
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges>
      <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
    </requestedPrivileges></security>
  </trustInfo>
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
      processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
</assembly>
"#;

/// The ids are repeated in src/windows/password.rs.
const PASSWORD_WINDOW: &str = r#"
#define TITLED_AND_CENTRED 0x80C808C8L // WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME | DS_CENTER | DS_SHELLFONT
#define ALWAYS_ON_TOP 0x00000008L
#define SCROLLING 0x0080L
#define HIDDEN_TEXT 0x00A0L
101 DIALOGEX 0, 0, 220, 118
STYLE TITLED_AND_CENTRED
EXSTYLE ALWAYS_ON_TOP
CAPTION "5cMonitor endpoint password"
FONT 9, "Segoe UI"
BEGIN
  LTEXT "&User name:", -1, 10, 12, 66, 9
  EDITTEXT 1001, 80, 10, 130, 13, SCROLLING
  LTEXT "&Password:", -1, 10, 31, 66, 9
  EDITTEXT 1002, 80, 29, 130, 13, HIDDEN_TEXT
  LTEXT "&Repeat password:", -1, 10, 50, 66, 9
  EDITTEXT 1003, 80, 48, 130, 13, HIDDEN_TEXT
  LTEXT "Prometheus needs both. Only a hash of the password is saved.", -1, 10, 69, 200, 18
  PUSHBUTTON "Re&move password", 1004, 10, 96, 74, 14
  DEFPUSHBUTTON "Save", 1, 104, 96, 50, 14
  PUSHBUTTON "Cancel", 2, 160, 96, 50, 14
END
"#;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id("assets/icon.ico", "1")
        .set("ProductName", "5cMonitor")
        .set("FileDescription", "5cMonitor")
        .set("OriginalFilename", "5cMonitor.exe")
        .set_manifest(MANIFEST)
        .append_rc_content(PASSWORD_WINDOW);
    res.compile().expect("embedding the icon, version info and password window");
}
