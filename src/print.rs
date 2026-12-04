//! Page Setup and printing. comdlg32 is loaded only when these are used.

use crate::ffi::*;
use crate::*;
use core::ptr::null;

pub fn page_setup() {
    let (dm, dn) = app_devices();
    let mut p: PAGESETUPDLGW = unsafe { core::mem::zeroed() };
    p.lStructSize = core::mem::size_of::<PAGESETUPDLGW>() as u32;
    p.hwndOwner = app_hwnd();
    p.hDevMode = *dm;
    p.hDevNames = *dn;
    p.Flags = PSD_MARGINS | PSD_INTHOUSANDTHSOFINCHES;
    p.rtMargin = *app_margins();
    if unsafe { PageSetupDlgW(&mut p) } != 0 {
        *app_margins() = p.rtMargin;
    }
    *dm = p.hDevMode;
    *dn = p.hDevNames;
}

/// Split into physical lines, expand tabs to 8 columns.
fn lines(text: &[u16]) -> Vec<Vec<u16>> {
    let mut out = Vec::new();
    let mut cur: Vec<u16> = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        if c == 13 || c == 10 {
            out.push(core::mem::take(&mut cur));
            if c == 13 && i + 1 < text.len() && text[i + 1] == 10 { i += 1; }
        } else if c == 9 {
            let n = 8 - cur.len() % 8;
            cur.extend(core::iter::repeat(b' ' as u16).take(n));
        } else {
            cur.push(c);
        }
        i += 1;
    }
    out.push(cur);
    out
}

/// `interactive == false` prints straight to the default printer (`notepad /p`).
pub fn print(interactive: bool) {
    let (dm, dn) = app_devices();
    let mut pd: PRINTDLGW = unsafe { core::mem::zeroed() };
    pd.lStructSize = core::mem::size_of::<PRINTDLGW>() as u32;
    pd.hwndOwner = app_hwnd();
    pd.hDevMode = *dm;
    pd.hDevNames = *dn;
    pd.Flags = PD_RETURNDC | PD_NOPAGENUMS | PD_USEDEVMODECOPIESANDCOLLATE
        | if app_has_selection() { 0 } else { PD_NOSELECTION }
        | if interactive { 0 } else { 0x400 /* PD_RETURNDEFAULT */ };
    pd.nCopies = 1;
    let ok = unsafe { PrintDlgW(&mut pd) };
    *dm = pd.hDevMode;
    *dn = pd.hDevNames;
    if ok == 0 {
        if unsafe { CommDlgExtendedError() } != 0 {
            app_msgbox("Failed to initialize print dialogs. Make sure that your printer is connected properly.");
        }
        return;
    }
    let dc = pd.hDC;
    if dc == 0 { return; }
    let text = app_text_for_print(pd.Flags & PD_SELECTION != 0);
    let ok = unsafe { render(dc, &text) };
    unsafe { DeleteDC(dc) };
    if !ok {
        app_msgbox(&format!("Cannot print the {} file. Be sure that your printer is connected properly.", app_title()));
    }
}

unsafe fn render(dc: HDC, text: &[u16]) -> bool {
    let lx = GetDeviceCaps(dc, LOGPIXELSX);
    let ly = GetDeviceCaps(dc, LOGPIXELSY);
    let offx = GetDeviceCaps(dc, PHYSICALOFFSETX);
    let offy = GetDeviceCaps(dc, PHYSICALOFFSETY);
    let pw = GetDeviceCaps(dc, PHYSICALWIDTH);
    let ph = GetDeviceCaps(dc, PHYSICALHEIGHT);
    let m = *app_margins();
    let left = m.left * lx / 1000 - offx;
    let right = pw - m.right * lx / 1000 - offx;
    let top = m.top * ly / 1000 - offy;
    let bottom = ph - m.bottom * ly / 1000 - offy;
    let width = right - left;

    let lf = logfont(-(point10() * ly / 720));
    let font = CreateFontIndirectW(&lf);
    let old = SelectObject(dc, font);
    SetBkMode(dc, TRANSPARENT);
    let mut tm: TEXTMETRICW = core::mem::zeroed();
    GetTextMetricsW(dc, &mut tm);
    let lh = (tm.tmHeight + tm.tmExternalLeading).max(1);

    // Header and footer sit in the top/bottom margin like the original's "&f" / "Page &p".
    let body_top = top;
    let body_bottom = bottom;
    if body_bottom - body_top < lh || width <= 0 {
        SelectObject(dc, old); DeleteObject(font);
        app_msgbox("Page too small to print one line.\nTry printing using smaller font.");
        return true;
    }

    let title = wide(&app_title());
    let di = DOCINFOW { cbSize: core::mem::size_of::<DOCINFOW>() as i32, lpszDocName: title.as_ptr(), lpszOutput: null(), lpszDatatype: null(), fwType: 0 };
    if StartDocW(dc, &di) <= 0 { SelectObject(dc, old); DeleteObject(font); return false; }

    let centered = |s: &[u16], y: i32| {
        let mut sz = POINT::default();
        GetTextExtentPoint32W(dc, s.as_ptr(), s.len() as i32, &mut sz);
        TextOutW(dc, left + (width - sz.x).max(0) / 2, y, s.as_ptr(), s.len() as i32);
    };

    let mut page = 0;
    let mut y = body_bottom; // forces a new page on the first line
    let mut failed = false;
    let mut page_open = false;
    let title_text: Vec<u16> = app_title().encode_utf16().collect();

    let emit = |seg: &[u16], y: &mut i32, page: &mut i32, page_open: &mut bool, failed: &mut bool| {
        if *y + lh > body_bottom {
            if *page_open && EndPage(dc) <= 0 { *failed = true; return; }
            if StartPage(dc) <= 0 { *failed = true; return; }
            *page_open = true;
            *page += 1;
            centered(&title_text, (top - 2 * lh).max(0));
            let f: Vec<u16> = format!("Page {}", page).encode_utf16().collect();
            centered(&f, (bottom + lh).min(ph - offy - lh));
            *y = body_top;
        }
        TextOutW(dc, left, *y, seg.as_ptr(), seg.len() as i32);
        *y += lh;
    };

    'outer: for line in lines(text) {
        let mut rest: &[u16] = &line;
        loop {
            if failed { break 'outer; }
            if rest.is_empty() { emit(&[], &mut y, &mut page, &mut page_open, &mut failed); break; }
            let mut fit = 0i32;
            let mut sz = POINT::default();
            GetTextExtentExPointW(dc, rest.as_ptr(), rest.len() as i32, width, &mut fit, core::ptr::null_mut(), &mut sz);
            let mut n = (fit.max(1) as usize).min(rest.len());
            if n < rest.len() {
                // Break at the last space if there is one.
                if let Some(sp) = rest[..n].iter().rposition(|&c| c == b' ' as u16) { if sp > 0 { n = sp + 1; } }
            }
            emit(&rest[..n], &mut y, &mut page, &mut page_open, &mut failed);
            rest = &rest[n..];
            if rest.is_empty() { break; }
        }
    }
    if failed { AbortDoc(dc); } else {
        if page_open { EndPage(dc); }
        EndDoc(dc);
    }
    SelectObject(dc, old);
    DeleteObject(font);
    !failed
}
