//! The Open dialog, for clips, a folder, or both.
//!
//! On Windows, the folder picker of the system dialog does not show files, and
//! no option lets it pick files and folders. So the app uses the file picker,
//! which shows the clips, and adds a "Use this folder" button to it, as in
//! Microsoft's Common File Dialog Modes sample:
//! <https://learn.microsoft.com/en-us/windows/win32/shell/samples-commonfiledialogmodes>

use eframe::Frame;
use std::path::{Path, PathBuf};

const TITLE: &str = "Open Live Photo clips or a folder";

/// Shows the dialog over the window. `folder` is where it starts. Returns the
/// chosen clips or folder, or `None` if the user cancels.
pub fn pick(frame: &Frame, folder: Option<&Path>) -> Option<Vec<PathBuf>> {
    #[cfg(windows)]
    let paths = win::pick(frame, folder);
    // The macOS dialog can pick files and folders.
    #[cfg(target_os = "macos")]
    let paths = dialog(frame, folder).pick_files_or_folders();
    // The dialogs on Linux cannot pick files and folders together, so a
    // folder opens with drag and drop or as an argument.
    #[cfg(all(unix, not(target_os = "macos")))]
    let paths = dialog(frame, folder).pick_files();
    paths.filter(|paths| !paths.is_empty())
}

#[cfg(not(windows))]
fn dialog(frame: &Frame, folder: Option<&Path>) -> rfd::FileDialog {
    let mut dialog = rfd::FileDialog::new()
        .set_parent(frame)
        .set_title(TITLE)
        .add_filter("Live Photo clips", &["mov", "MOV"]);
    if let Some(folder) = folder {
        dialog = dialog.set_directory(folder);
    }
    dialog
}

#[cfg(windows)]
mod win {
    use super::TITLE;
    use eframe::Frame;
    use listener::{Events, Events_Impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::RefCell;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use windows::core::{Interface, Ref, Result, BOOL, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{E_NOTIMPL, HWND, S_OK};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileDialog, IFileDialogControlEvents_Impl, IFileDialogCustomize,
        IFileDialogEvents, IFileDialogEvents_Impl, IFileOpenDialog, IShellItem,
        SHCreateItemFromParsingName, FDE_OVERWRITE_RESPONSE, FDE_SHAREVIOLATION_RESPONSE,
        FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
        SIGDN_FILESYSPATH,
    };

    const USE_FOLDER: u32 = 1;

    pub fn pick(frame: &Frame, folder: Option<&Path>) -> Option<Vec<PathBuf>> {
        // winit has already started COM on this thread, for drag and drop. A
        // second start returns S_FALSE and must be ended too.
        // SAFETY: called on the window's thread, and ended on the same thread.
        let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let paths = show(owner(frame), folder);
        if started {
            // SAFETY: ends the start above.
            unsafe { CoUninitialize() };
        }
        paths.ok().flatten()
    }

    fn owner(frame: &Frame) -> Option<HWND> {
        match frame.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
            _ => None,
        }
    }

    fn show(owner: Option<HWND>, folder: Option<&Path>) -> Result<Option<Vec<PathBuf>>> {
        let chosen_folder = Rc::new(RefCell::new(None));
        let events: IFileDialogEvents = Events {
            folder: Rc::clone(&chosen_folder),
        }
        .into();
        let filter_name = HSTRING::from("Live Photo clips (*.mov)");
        let filter_spec = HSTRING::from("*.mov");
        let filters = [COMDLG_FILTERSPEC {
            pszName: PCWSTR(filter_name.as_ptr()),
            pszSpec: PCWSTR(filter_spec.as_ptr()),
        }];

        // SAFETY: every pointer passed to the dialog outlives the call that
        // gets it, and the dialog lives only in this function.
        unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(
                dialog.GetOptions()?
                    | FOS_ALLOWMULTISELECT
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_FILEMUSTEXIST,
            )?;
            dialog.SetTitle(&HSTRING::from(TITLE))?;
            dialog.SetFileTypes(&filters)?;
            if let Some(folder) = folder {
                let item =
                    SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder), None);
                if let Ok(item) = item {
                    dialog.SetFolder(&item)?;
                }
            }
            let customize: IFileDialogCustomize = dialog.cast()?;
            customize.AddPushButton(USE_FOLDER, &HSTRING::from("Use this folder"))?;
            let cookie = dialog.Advise(&events)?;
            let shown = dialog.Show(owner);
            dialog.Unadvise(cookie)?;

            if let Some(folder) = chosen_folder.take() {
                return Ok(Some(vec![folder]));
            }
            // The user cancelled, or closed the dialog.
            if shown.is_err() {
                return Ok(None);
            }
            let items = dialog.GetResults()?;
            let paths = (0..items.GetCount()?)
                .map(|i| path(&items.GetItemAt(i)?))
                .collect::<Result<Vec<_>>>()?;
            Ok(Some(paths))
        }
    }

    /// Returns the file system path of a shell item.
    ///
    /// # Safety
    ///
    /// `item` must be a valid shell item.
    unsafe fn path(item: &IShellItem) -> Result<PathBuf> {
        // SAFETY: the dialog has FOS_FORCEFILESYSTEM, so the item has a path;
        // the name is freed after the copy.
        unsafe {
            let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = OsString::from_wide(name.as_wide());
            CoTaskMemFree(Some(name.0 as *const _));
            Ok(PathBuf::from(path))
        }
    }

    #[allow(
        clippy::inline_always,
        clippy::ref_as_ptr,
        reason = "the `implement` macro writes code that these lints flag"
    )]
    mod listener {
        use std::cell::RefCell;
        use std::path::PathBuf;
        use std::rc::Rc;
        use windows::Win32::UI::Shell::{IFileDialogControlEvents, IFileDialogEvents};
        use windows_core::implement;

        /// Listens for the "Use this folder" button.
        #[implement(IFileDialogEvents, IFileDialogControlEvents)]
        pub struct Events {
            pub folder: Rc<RefCell<Option<PathBuf>>>,
        }
    }

    impl IFileDialogControlEvents_Impl for Events_Impl {
        fn OnButtonClicked(&self, dialog: Ref<IFileDialogCustomize>, control: u32) -> Result<()> {
            if control != USE_FOLDER {
                return Ok(());
            }
            let dialog: IFileDialog = dialog.ok()?.cast()?;
            // SAFETY: the dialog calls this while it is open.
            unsafe {
                // A folder with no path, such as This PC, cannot be used, so
                // the dialog stays open.
                let Ok(folder) = dialog.GetFolder().and_then(|item| path(&item)) else {
                    return Ok(());
                };
                *self.folder.borrow_mut() = Some(folder);
                dialog.Close(S_OK)
            }
        }

        fn OnItemSelected(&self, _: Ref<IFileDialogCustomize>, _: u32, _: u32) -> Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn OnCheckButtonToggled(
            &self,
            _: Ref<IFileDialogCustomize>,
            _: u32,
            _: BOOL,
        ) -> Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn OnControlActivating(&self, _: Ref<IFileDialogCustomize>, _: u32) -> Result<()> {
            Err(E_NOTIMPL.into())
        }
    }

    /// The dialog takes the listener only as this interface. The events
    /// accept what the user does, so the dialog works as usual.
    impl IFileDialogEvents_Impl for Events_Impl {
        fn OnFileOk(&self, _: Ref<IFileDialog>) -> Result<()> {
            Ok(())
        }

        fn OnFolderChanging(&self, _: Ref<IFileDialog>, _: Ref<IShellItem>) -> Result<()> {
            Ok(())
        }

        fn OnFolderChange(&self, _: Ref<IFileDialog>) -> Result<()> {
            Ok(())
        }

        fn OnSelectionChange(&self, _: Ref<IFileDialog>) -> Result<()> {
            Ok(())
        }

        fn OnShareViolation(
            &self,
            _: Ref<IFileDialog>,
            _: Ref<IShellItem>,
        ) -> Result<FDE_SHAREVIOLATION_RESPONSE> {
            Err(E_NOTIMPL.into())
        }

        fn OnTypeChange(&self, _: Ref<IFileDialog>) -> Result<()> {
            Ok(())
        }

        fn OnOverwrite(
            &self,
            _: Ref<IFileDialog>,
            _: Ref<IShellItem>,
        ) -> Result<FDE_OVERWRITE_RESPONSE> {
            Err(E_NOTIMPL.into())
        }
    }
}
