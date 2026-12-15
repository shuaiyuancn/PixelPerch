//! Windows Shell helpers: listing installed apps and revealing a file in its folder.

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, SHCreateItemFromParsingName, SHGetIDListFromObject, SHOpenFolderAndSelectItems, SIGDN,
    SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};
use windows::core::{HSTRING, Result, w};

use crate::log;
use crate::taskbar::pins::valid_app_id;

fn name_of(item: &IShellItem, kind: SIGDN) -> Option<String> {
    unsafe {
        let p = item.GetDisplayName(kind).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty())
    }
}

/// Every app in Windows' Applications folder (what Start lists).
fn apps() -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            let mut got = 0;
            items.Next(&mut next, Some(&mut got))?;
            let Some(item) = next[0].take().filter(|_| got == 1) else { break };
            let both = (name_of(&item, SIGDN_NORMALDISPLAY), name_of(&item, SIGDN_PARENTRELATIVEPARSING));
            if let (Some(name), Some(id)) = both {
                if valid_app_id(&id) {
                    out.push((name, id));
                }
            }
        }
    }
    Ok(out)
}

/// The apps Windows lists, as (name, AppUserModelID); none if they can't
/// be read. Call with COM started on this thread.
pub fn app_list() -> Vec<(String, String)> {
    match apps() {
        Ok(list) => list,
        Err(e) => {
            log::debug(&format!("listing apps failed: {e}"));
            Vec::new()
        }
    }
}

/// Opens the folder `path` is in, with it selected.
pub fn show_in_folder(path: &str) {
    let shown = || -> Result<()> {
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            let list = SHGetIDListFromObject(&item)?;
            let done = SHOpenFolderAndSelectItems(list, None, 0);
            CoTaskMemFree(Some(list as *const _));
            done
        }
    };
    if let Err(e) = shown() {
        log::debug(&format!("show in folder failed: {e}"));
    }
}
