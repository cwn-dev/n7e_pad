//! Embeds the application manifest (Common Controls v6 visual styles and
//! per-monitor-v2 DPI awareness) without needing rc.exe or windres.
//!
//! We emit a tiny COFF object containing a `.rsrc` section with one
//! RT_MANIFEST resource (type 24, id 1, lang 0x0409) and hand it to the linker.

use std::{env, fs, path::PathBuf};

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="NotepadRs" version="1.0.0.0" processorArchitecture="amd64"/>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
</assembly>
"#;

fn u16le(v: &mut Vec<u8>, x: u16) { v.extend_from_slice(&x.to_le_bytes()); }
fn u32le(v: &mut Vec<u8>, x: u32) { v.extend_from_slice(&x.to_le_bytes()); }

/// IMAGE_RESOURCE_DIRECTORY with a single id entry.
fn dir_with_one_id(v: &mut Vec<u8>, id: u32, target: u32) {
    u32le(v, 0); u32le(v, 0); u16le(v, 0); u16le(v, 0); // chars, time, major, minor
    u16le(v, 0); u16le(v, 1); // named entries, id entries
    u32le(v, id); u32le(v, target);
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_WINDOWS").is_err() { return; }

    // ---- .rsrc section body ----
    let mut s = Vec::new();
    dir_with_one_id(&mut s, 24, 0x8000_0000 | 24);      // type RT_MANIFEST -> dir @24
    dir_with_one_id(&mut s, 1, 0x8000_0000 | 48);       // name 1 -> dir @48
    dir_with_one_id(&mut s, 0x0409, 72);                 // lang -> data entry @72
    let data_off = 72 + 16u32;
    u32le(&mut s, data_off);                              // OffsetToData (RVA, relocated)
    u32le(&mut s, MANIFEST.len() as u32);
    u32le(&mut s, 0); u32le(&mut s, 0);
    s.extend_from_slice(MANIFEST.as_bytes());
    while s.len() % 8 != 0 { s.push(0); }

    // ---- COFF object ----
    let hdr = 20u32; let sect = 40u32;
    let raw_ptr = hdr + sect;
    let reloc_ptr = raw_ptr + s.len() as u32;
    let sym_ptr = reloc_ptr + 10;
    let mut o = Vec::new();
    u16le(&mut o, 0x8664); u16le(&mut o, 1); u32le(&mut o, 0);
    u32le(&mut o, sym_ptr); u32le(&mut o, 1); u16le(&mut o, 0); u16le(&mut o, 0);
    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0); u32le(&mut o, 0); u32le(&mut o, s.len() as u32); u32le(&mut o, raw_ptr);
    u32le(&mut o, reloc_ptr); u32le(&mut o, 0); u16le(&mut o, 1); u16le(&mut o, 0);
    u32le(&mut o, 0x4030_0040); // INITIALIZED_DATA | ALIGN_4 | MEM_READ
    o.extend_from_slice(&s);
    u32le(&mut o, 72); u32le(&mut o, 0); u16le(&mut o, 3); // ADDR32NB -> symbol 0
    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0); u16le(&mut o, 1); u16le(&mut o, 0); o.push(3); o.push(0);
    u32le(&mut o, 4); // empty string table

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("manifest_res.o");
    fs::write(&out, o).unwrap();
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
