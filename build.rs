//! Embeds the application manifest (Common Controls v6 visual styles and
//! per-monitor-v2 DPI awareness) and the app icon without rc.exe or windres.
//!
//! We emit a small COFF object containing a `.rsrc` section (RT_MANIFEST 1,
//! RT_GROUP_ICON 1 and its RT_ICON images, from assets/n7e.ico, and
//! RT_VERSION 1, the name and description Explorer and Task Manager show) and hand it
//! to the linker. Regenerate the .ico with tools/make-icon.ps1.

use std::{env, fs, path::PathBuf};

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="n7e_pad" version="1.0.0.0" processorArchitecture="amd64"/>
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
fn rd16(b: &[u8], o: usize) -> u16 { u16::from_le_bytes([b[o], b[o + 1]]) }
fn rd32(b: &[u8], o: usize) -> u32 { u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) }

const RT_ICON: u32 = 3;
const RT_VERSION: u32 = 16;
const RT_GROUP_ICON: u32 = 14;
const RT_MANIFEST: u32 = 24;

struct Res { ty: u32, id: u32, lang: u32, data: Vec<u8> }

/// Shown by Explorer's Properties > Details and by Task Manager, which lists
/// the process under its FileDescription.
const PRODUCT_NAME: &str = "n7e_pad";
const FILE_DESCRIPTION: &str = "n7e_pad text editor";

fn pad4(v: &mut Vec<u8>) { while v.len() % 4 != 0 { v.push(0); } }

/// One VS_VERSIONINFO node: wLength, wValueLength, wType, the key (UTF-16,
/// null-terminated), the value and the children, each 32-bit aligned.
/// `value_len` is in bytes for binary values and in characters for text.
fn ver_node(key: &str, text: bool, value: &[u8], value_len: u16, children: &[Vec<u8>]) -> Vec<u8> {
    let mut v = vec![0; 6];
    for c in key.encode_utf16().chain([0]) { u16le(&mut v, c); }
    pad4(&mut v);
    v.extend_from_slice(value);
    for c in children { pad4(&mut v); v.extend_from_slice(c); }
    let len = v.len() as u16;
    v[0..2].copy_from_slice(&len.to_le_bytes());
    v[2..4].copy_from_slice(&value_len.to_le_bytes());
    v[4..6].copy_from_slice(&(text as u16).to_le_bytes());
    v
}

fn ver_string(key: &str, val: &str) -> Vec<u8> {
    let mut b = Vec::new();
    for c in val.encode_utf16().chain([0]) { u16le(&mut b, c); }
    ver_node(key, true, &b, (b.len() / 2) as u16, &[])
}

/// The RT_VERSION resource: fixed file info plus British English / Unicode strings.
fn version_resource(version: &str) -> Vec<u8> {
    // "1.2.3" or "1.2.3-rc1" -> [1, 2, 3, 0]
    let mut n = [0u16; 4];
    for (slot, part) in n.iter_mut().zip(version.split('.')) {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        *slot = digits.parse().unwrap_or(0);
    }
    let ms = (n[0] as u32) << 16 | n[1] as u32;
    let ls = (n[2] as u32) << 16 | n[3] as u32;
    let mut fixed = Vec::new();
    for x in [0xFEEF_04BD, 0x0001_0000, ms, ls, ms, ls, // signature, struct version, file and product version
              0x3F, 0, 0x0004_0004, 1, 0, 0, 0] {     // flags mask, flags, VOS_NT_WINDOWS32, VFT_APP, subtype, date
        u32le(&mut fixed, x);
    }
    let exe = format!("{PRODUCT_NAME}.exe");
    let table = ver_node("080904B0", true, &[], 0, &[
        ver_string("FileDescription", FILE_DESCRIPTION),
        ver_string("FileVersion", version),
        ver_string("InternalName", PRODUCT_NAME),
        ver_string("OriginalFilename", &exe),
        ver_string("ProductName", PRODUCT_NAME),
        ver_string("ProductVersion", version),
    ]);
    let strings = ver_node("StringFileInfo", true, &[], 0, &[table]);
    let mut lang = Vec::new();
    u16le(&mut lang, 0x0809); u16le(&mut lang, 0x04B0);
    let vars = ver_node("VarFileInfo", true, &[], 0, &[ver_node("Translation", false, &lang, 4, &[])]);
    ver_node("VS_VERSION_INFO", false, &fixed, fixed.len() as u16, &[strings, vars])
}

/// Splits an .ico file into RT_ICON images (ids 1..=n) plus the RT_GROUP_ICON
/// directory (id 1) that points at them by id instead of file offset.
fn icon_resources(ico: &[u8], out: &mut Vec<Res>) {
    let n = rd16(ico, 4) as usize;
    let mut grp = Vec::new();
    u16le(&mut grp, 0); u16le(&mut grp, 1); u16le(&mut grp, n as u16);
    for i in 0..n {
        let e = 6 + 16 * i;
        let (size, off) = (rd32(ico, e + 8) as usize, rd32(ico, e + 12) as usize);
        grp.extend_from_slice(&ico[e..e + 8]);           // w, h, colors, reserved, planes, bpp
        u32le(&mut grp, size as u32);
        u16le(&mut grp, (i + 1) as u16);
        out.push(Res { ty: RT_ICON, id: (i + 1) as u32, lang: 0, data: ico[off..off + size].to_vec() });
    }
    out.push(Res { ty: RT_GROUP_ICON, id: 1, lang: 0, data: grp });
}

fn dir_header(v: &mut Vec<u8>, ids: u16) {
    u32le(v, 0); u32le(v, 0); u16le(v, 0); u16le(v, 0); // chars, time, major, minor
    u16le(v, 0); u16le(v, ids);                          // named entries, id entries
}

/// Serialises the three-level resource tree (type -> id -> language -> data).
/// Returns the section bytes and the offsets of the OffsetToData fields that
/// need an ADDR32NB relocation.
fn rsrc_section(res: &mut Vec<Res>) -> (Vec<u8>, Vec<u32>) {
    res.sort_by_key(|r| (r.ty, r.id));
    let mut types: Vec<u32> = res.iter().map(|r| r.ty).collect();
    types.dedup();

    let mut off = 16 + 8 * types.len() as u32;
    let mut type_dir = Vec::new();
    for &t in &types {
        type_dir.push(off);
        off += 16 + 8 * res.iter().filter(|r| r.ty == t).count() as u32;
    }
    let lang_dir: Vec<u32> = res.iter().map(|_| { let o = off; off += 24; o }).collect();
    let entry: Vec<u32> = res.iter().map(|_| { let o = off; off += 16; o }).collect();
    let data: Vec<u32> = res.iter().map(|r| {
        off = (off + 7) & !7;
        let o = off; off += r.data.len() as u32; o
    }).collect();

    let mut s = Vec::new();
    dir_header(&mut s, types.len() as u16);
    for (i, &t) in types.iter().enumerate() { u32le(&mut s, t); u32le(&mut s, 0x8000_0000 | type_dir[i]); }
    for &t in &types {
        dir_header(&mut s, res.iter().filter(|r| r.ty == t).count() as u16);
        for (i, r) in res.iter().enumerate().filter(|(_, r)| r.ty == t) {
            u32le(&mut s, r.id); u32le(&mut s, 0x8000_0000 | lang_dir[i]);
        }
    }
    for (i, r) in res.iter().enumerate() { dir_header(&mut s, 1); u32le(&mut s, r.lang); u32le(&mut s, entry[i]); }
    let mut relocs = Vec::new();
    for (i, r) in res.iter().enumerate() {
        relocs.push(s.len() as u32);
        u32le(&mut s, data[i]); u32le(&mut s, r.data.len() as u32); u32le(&mut s, 0); u32le(&mut s, 0);
    }
    for (i, r) in res.iter().enumerate() {
        s.resize(data[i] as usize, 0);
        s.extend_from_slice(&r.data);
    }
    while s.len() % 8 != 0 { s.push(0); }
    (s, relocs)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/n7e.ico");

    // Version shown in Help > About. The release workflow sets RELEASE_VERSION
    // to the GitHub release tag (e.g. "v1.2.0"); local builds fall back to the
    // version in Cargo.toml.
    println!("cargo:rerun-if-env-changed=RELEASE_VERSION");
    let version = env::var("RELEASE_VERSION").ok()
        .map(|v| v.trim().trim_start_matches(['v', 'V']).to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| env::var("CARGO_PKG_VERSION").unwrap());
    println!("cargo:rustc-env=APP_VERSION={version}");

    if env::var("CARGO_CFG_WINDOWS").is_err() { return; }

    let mut res = vec![Res { ty: RT_MANIFEST, id: 1, lang: 0x0409, data: MANIFEST.as_bytes().to_vec() }];
    icon_resources(&fs::read("assets/n7e.ico").expect("assets/n7e.ico"), &mut res);
    res.push(Res { ty: RT_VERSION, id: 1, lang: 0x0809, data: version_resource(&version) });
    let (s, relocs) = rsrc_section(&mut res);

    // ---- COFF object: one .rsrc section, its relocations, one section symbol ----
    let hdr = 20u32; let sect = 40u32;
    let raw_ptr = hdr + sect;
    let reloc_ptr = raw_ptr + s.len() as u32;
    let sym_ptr = reloc_ptr + 10 * relocs.len() as u32;
    let mut o = Vec::new();
    u16le(&mut o, 0x8664); u16le(&mut o, 1); u32le(&mut o, 0);
    u32le(&mut o, sym_ptr); u32le(&mut o, 1); u16le(&mut o, 0); u16le(&mut o, 0);
    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0); u32le(&mut o, 0); u32le(&mut o, s.len() as u32); u32le(&mut o, raw_ptr);
    u32le(&mut o, reloc_ptr); u32le(&mut o, 0); u16le(&mut o, relocs.len() as u16); u16le(&mut o, 0);
    u32le(&mut o, 0x4030_0040); // INITIALIZED_DATA | ALIGN_4 | MEM_READ
    o.extend_from_slice(&s);
    for r in relocs { u32le(&mut o, r); u32le(&mut o, 0); u16le(&mut o, 3); } // ADDR32NB -> symbol 0
    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0); u16le(&mut o, 1); u16le(&mut o, 0); o.push(3); o.push(0);
    u32le(&mut o, 4); // empty string table

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("resources.o");
    fs::write(&out, o).unwrap();
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
