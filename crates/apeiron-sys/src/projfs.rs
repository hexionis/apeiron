//! Projected File System, the part of Windows that shows files a program
//! gives it as if they were in a folder (MOUNT.md §3.3).
//!
//! It is an optional feature of Windows, so its library is loaded when it is
//! first used; linked in the usual way, `apeiron` would not start at all
//! where it is off.

use std::io;

/// A file, folder or link as a folder shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// In units of 100 ns since 1601.
    pub modified: i64,
    /// Where a symbolic link leads.
    pub target: Option<String>,
}

/// Gives the files. Paths start below the folder and have `\` between their
/// parts; the folder itself is the empty path. Called from several threads.
pub trait Provider: Send + Sync {
    fn list(&self, path: &str) -> io::Result<Vec<Item>>;
    /// The item at `path`, which will then be on the disk, with the name as
    /// it is spelled there.
    fn item(&self, path: &str) -> io::Result<Item>;
    /// Fills `buf` with the file's bytes from `offset`.
    fn read(&self, path: &str, offset: u64, buf: &mut [u8]) -> io::Result<()>;
}

#[cfg(windows)]
pub use imp::Projection;

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::ffi::{CStr, c_void};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_PATH_NOT_FOUND, ERROR_READ_FAULT,
        ERROR_WRITE_PROTECT, HMODULE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY,
    };
    use windows_sys::Win32::Storage::ProjectedFileSystem::*;
    use windows_sys::Win32::System::Com::CoCreateGuid;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::core::{GUID, HRESULT, PCWSTR, w};

    use super::{Item, Provider};

    type Context = PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT;
    type Buffer = PRJ_DIR_ENTRY_BUFFER_HANDLE;

    /// The functions of projectedfslib.dll.
    struct Library {
        mark: unsafe extern "system" fn(
            PCWSTR,
            PCWSTR,
            *const PRJ_PLACEHOLDER_VERSION_INFO,
            *const GUID,
        ) -> HRESULT,
        start: unsafe extern "system" fn(
            PCWSTR,
            *const PRJ_CALLBACKS,
            *const c_void,
            *const PRJ_STARTVIRTUALIZING_OPTIONS,
            *mut Context,
        ) -> HRESULT,
        stop: unsafe extern "system" fn(Context),
        delete: unsafe extern "system" fn(
            Context,
            PCWSTR,
            PRJ_UPDATE_TYPES,
            *mut PRJ_UPDATE_FAILURE_CAUSES,
        ) -> HRESULT,
        state: unsafe extern "system" fn(PCWSTR, *mut PRJ_FILE_STATE) -> HRESULT,
        allocate: unsafe extern "system" fn(Context, usize) -> *mut c_void,
        free: unsafe extern "system" fn(*const c_void),
        write_data:
            unsafe extern "system" fn(Context, *const GUID, *const c_void, u64, u32) -> HRESULT,
        write_item:
            unsafe extern "system" fn(Context, PCWSTR, *const PRJ_PLACEHOLDER_INFO, u32) -> HRESULT,
        add_entry: unsafe extern "system" fn(PCWSTR, *const PRJ_FILE_BASIC_INFO, Buffer) -> HRESULT,
        compare: unsafe extern "system" fn(PCWSTR, PCWSTR) -> i32,
        matches: unsafe extern "system" fn(PCWSTR, PCWSTR) -> bool,
        links: Option<Links>,
    }

    /// Symbolic links need Windows 10 version 2004; before it they are left
    /// out.
    struct Links {
        write_item: unsafe extern "system" fn(
            Context,
            PCWSTR,
            *const PRJ_PLACEHOLDER_INFO,
            u32,
            *const PRJ_EXTENDED_INFO,
        ) -> HRESULT,
        add_entry: unsafe extern "system" fn(
            Buffer,
            PCWSTR,
            *const PRJ_FILE_BASIC_INFO,
            *const PRJ_EXTENDED_INFO,
        ) -> HRESULT,
    }

    /// The function `name` of `library`.
    ///
    /// # Safety
    ///
    /// `F` must be the type of a pointer to that function.
    unsafe fn function<F: Copy>(library: HMODULE, name: &CStr) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<usize>()) };
        // SAFETY: the library stays loaded and the name ends with NUL.
        let f = unsafe { GetProcAddress(library, name.as_ptr().cast()) }?;
        // SAFETY: both are pointers to a function, of the type the caller
        // vouches for.
        Some(unsafe { std::mem::transmute_copy(&f) })
    }

    fn library() -> io::Result<&'static Library> {
        static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
        let load = || {
            // SAFETY: the name is a NUL-terminated constant; only the
            // system's own folder is searched.
            let l = unsafe {
                LoadLibraryExW(
                    w!("projectedfslib.dll"),
                    null_mut(),
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            };
            if l.is_null() {
                return None;
            }
            // SAFETY: the types are those projectedfslib.h declares.
            unsafe {
                Some(Library {
                    mark: function(l, c"PrjMarkDirectoryAsPlaceholder")?,
                    start: function(l, c"PrjStartVirtualizing")?,
                    stop: function(l, c"PrjStopVirtualizing")?,
                    delete: function(l, c"PrjDeleteFile")?,
                    state: function(l, c"PrjGetOnDiskFileState")?,
                    allocate: function(l, c"PrjAllocateAlignedBuffer")?,
                    free: function(l, c"PrjFreeAlignedBuffer")?,
                    write_data: function(l, c"PrjWriteFileData")?,
                    write_item: function(l, c"PrjWritePlaceholderInfo")?,
                    add_entry: function(l, c"PrjFillDirEntryBuffer")?,
                    compare: function(l, c"PrjFileNameCompare")?,
                    matches: function(l, c"PrjFileNameMatch")?,
                    links: function(l, c"PrjWritePlaceholderInfo2")
                        .zip(function(l, c"PrjFillDirEntryBuffer2"))
                        .map(|(write_item, add_entry)| Links {
                            write_item,
                            add_entry,
                        }),
                })
            }
        };
        LIBRARY.get_or_init(load).as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "the Windows feature Projected File System is off; as administrator, run \
                 `Enable-WindowsOptionalFeature -Online -FeatureName Client-ProjFS` in PowerShell",
            )
        })
    }

    const fn hresult(code: u32) -> HRESULT {
        // HRESULT_FROM_WIN32 of winerror.h.
        ((code & 0xffff) | 0x8007_0000) as HRESULT
    }

    fn check(result: HRESULT) -> io::Result<()> {
        if result >= 0 {
            return Ok(());
        }
        let code = result as u32;
        Err(if code & 0xffff_0000 == 0x8007_0000 {
            io::Error::from_raw_os_error((code & 0xffff) as i32)
        } else {
            io::Error::other(format!("Projected File System error {code:#010x}"))
        })
    }

    fn answer(result: io::Result<()>) -> HRESULT {
        match result {
            Ok(()) => 0,
            Err(e) => hresult(match e.raw_os_error() {
                Some(code) => code as u32,
                None if e.kind() == io::ErrorKind::NotFound => ERROR_FILE_NOT_FOUND,
                None => ERROR_READ_FAULT,
            }),
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// # Safety
    ///
    /// `s` must be null or point to a string that ends with NUL.
    unsafe fn string(s: PCWSTR) -> Vec<u16> {
        let mut out = Vec::new();
        if !s.is_null() {
            // SAFETY: the NUL has not been passed yet.
            while let c @ 1.. = unsafe { *s.add(out.len()) } {
                out.push(c);
            }
        }
        out
    }

    /// A listing under way.
    struct Listing {
        items: Vec<(Vec<u16>, Item)>,
        next: usize,
        /// What the names must match; empty for all.
        pattern: Option<Vec<u16>>,
    }

    /// The parts of a GUID.
    type Id = (u32, u16, u16, [u8; 8]);
    type Listings = HashMap<Id, Listing>;

    struct Shared {
        library: &'static Library,
        provider: Arc<dyn Provider>,
        listings: Mutex<Listings>,
    }

    fn id(guid: &GUID) -> Id {
        (guid.data1, guid.data2, guid.data3, guid.data4)
    }

    impl Shared {
        fn listings(&self) -> MutexGuard<'_, Listings> {
            self.listings.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn hidden(&self, item: &Item) -> bool {
            item.target.is_some() && self.library.links.is_none()
        }
    }

    fn basic(item: &Item) -> PRJ_FILE_BASIC_INFO {
        PRJ_FILE_BASIC_INFO {
            IsDirectory: item.is_dir,
            FileSize: i64::try_from(item.size).unwrap_or(i64::MAX),
            CreationTime: item.modified,
            LastAccessTime: item.modified,
            LastWriteTime: item.modified,
            ChangeTime: item.modified,
            FileAttributes: if item.is_dir {
                FILE_ATTRIBUTE_DIRECTORY
            } else {
                FILE_ATTRIBUTE_READONLY
            },
        }
    }

    /// The link part of an item; `target` must outlive what is returned.
    fn link(target: &[u16]) -> PRJ_EXTENDED_INFO {
        PRJ_EXTENDED_INFO {
            InfoType: PRJ_EXT_INFO_TYPE_SYMLINK,
            NextInfoOffset: 0,
            Anonymous: PRJ_EXTENDED_INFO_0 {
                Symlink: PRJ_EXTENDED_INFO_0_0 {
                    TargetName: target.as_ptr(),
                },
            },
        }
    }

    /// What a callback is called with: the projection and the path.
    ///
    /// # Safety
    ///
    /// `data` must be what the system passed to a callback of a projection
    /// that has not been stopped.
    unsafe fn called<'a>(data: *const PRJ_CALLBACK_DATA) -> (&'a Shared, String) {
        // SAFETY: the context is the `Shared` given to `start`, which is
        // freed only after `stop`, and that waits for running callbacks.
        let shared = unsafe { &*(*data).InstanceContext.cast::<Shared>() };
        // SAFETY: the system passes a NUL-terminated path.
        let path = unsafe { string((*data).FilePathName) };
        (shared, String::from_utf16_lossy(&path))
    }

    unsafe extern "system" fn start_listing(
        data: *const PRJ_CALLBACK_DATA,
        listing: *const GUID,
    ) -> HRESULT {
        // SAFETY: called by the system with its own data.
        let ((shared, path), listing) = unsafe { (called(data), id(&*listing)) };
        answer(shared.provider.list(&path).map(|items| {
            let mut items: Vec<_> = items
                .into_iter()
                .filter(|i| !shared.hidden(i))
                .map(|i| (wide(&i.name), i))
                .collect();
            // SAFETY: both names end with NUL.
            items.sort_by(|a, b| unsafe {
                (shared.library.compare)(a.0.as_ptr(), b.0.as_ptr()).cmp(&0)
            });
            shared.listings().insert(
                listing,
                Listing {
                    items,
                    next: 0,
                    pattern: None,
                },
            );
        }))
    }

    unsafe extern "system" fn end_listing(
        data: *const PRJ_CALLBACK_DATA,
        listing: *const GUID,
    ) -> HRESULT {
        // SAFETY: called by the system with its own data.
        let ((shared, _), listing) = unsafe { (called(data), id(&*listing)) };
        shared.listings().remove(&listing);
        0
    }

    unsafe extern "system" fn continue_listing(
        data: *const PRJ_CALLBACK_DATA,
        listing: *const GUID,
        pattern: PCWSTR,
        buffer: Buffer,
    ) -> HRESULT {
        // SAFETY: called by the system with its own data.
        let ((shared, _), listing, flags) = unsafe { (called(data), id(&*listing), (*data).Flags) };
        let mut listings = shared.listings();
        let Some(listing) = listings.get_mut(&listing) else {
            return hresult(ERROR_READ_FAULT);
        };
        if listing.pattern.is_none() || flags & PRJ_CB_DATA_FLAG_ENUM_RESTART_SCAN != 0 {
            // SAFETY: the pattern is null or ends with NUL.
            let mut p = unsafe { string(pattern) };
            if !p.is_empty() {
                p.push(0);
            }
            listing.pattern = Some(p);
            listing.next = 0;
        }
        let pattern = listing.pattern.as_deref().unwrap_or_default();
        let mut added = false;
        while let Some((name, item)) = listing.items.get(listing.next) {
            // SAFETY: both end with NUL.
            let wanted = pattern.is_empty()
                || unsafe { (shared.library.matches)(name.as_ptr(), pattern.as_ptr()) };
            if wanted {
                let info = basic(item);
                let target = item.target.as_deref().map(wide);
                let result = match (&target, &shared.library.links) {
                    (Some(target), Some(links)) => {
                        let link = link(target);
                        // SAFETY: everything pointed to lives until the call
                        // returns; the buffer is the system's.
                        unsafe { (links.add_entry)(buffer, name.as_ptr(), &info, &link) }
                    }
                    // SAFETY: as above.
                    _ => unsafe { (shared.library.add_entry)(name.as_ptr(), &info, buffer) },
                };
                if result == hresult(ERROR_INSUFFICIENT_BUFFER) && added {
                    // The rest is asked for in the next call.
                    return 0;
                }
                if result < 0 {
                    return result;
                }
                added = true;
            }
            listing.next += 1;
        }
        0
    }

    unsafe extern "system" fn give_item(data: *const PRJ_CALLBACK_DATA) -> HRESULT {
        // SAFETY: called by the system with its own data.
        let ((shared, path), context) =
            unsafe { (called(data), (*data).NamespaceVirtualizationContext) };
        // Creating a file asks for it first, and goes on only if the file is
        // not found. This other answer reads the same to a program that
        // looks for the file, but nothing new can be made: the system tells
        // about new files only when it is too late to refuse them.
        const NOTHING_THERE: HRESULT = hresult(ERROR_PATH_NOT_FOUND);
        let item = match shared.provider.item(&path) {
            Ok(item) if !shared.hidden(&item) => item,
            Ok(_) => return NOTHING_THERE,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return NOTHING_THERE,
            Err(e) => return answer(Err(e)),
        };
        // The path as asked for, with the name as it is spelled.
        let path = match path.rsplit_once('\\') {
            Some((parent, _)) => wide(&format!("{parent}\\{}", item.name)),
            None => wide(&item.name),
        };
        let info = PRJ_PLACEHOLDER_INFO {
            FileBasicInfo: basic(&item),
            ..Default::default()
        };
        let size = size_of::<PRJ_PLACEHOLDER_INFO>() as u32;
        let target = item.target.as_deref().map(wide);
        match (&target, &shared.library.links) {
            (Some(target), Some(links)) => {
                let link = link(target);
                // SAFETY: everything pointed to lives until the call returns.
                unsafe { (links.write_item)(context, path.as_ptr(), &info, size, &link) }
            }
            // SAFETY: as above.
            _ => unsafe { (shared.library.write_item)(context, path.as_ptr(), &info, size) },
        }
    }

    unsafe extern "system" fn give_data(
        data: *const PRJ_CALLBACK_DATA,
        offset: u64,
        length: u32,
    ) -> HRESULT {
        /// A multiple of every disk's sector, as unbuffered reads need.
        const PART: u32 = 1024 * 1024;
        // SAFETY: called by the system with its own data.
        let ((shared, path), context, stream) = unsafe {
            (
                called(data),
                (*data).NamespaceVirtualizationContext,
                (*data).DataStreamId,
            )
        };
        let size = length.min(PART) as usize;
        // SAFETY: the context is that of the running projection.
        let buffer = unsafe { (shared.library.allocate)(context, size) };
        if buffer.is_null() {
            return answer(Err(io::ErrorKind::OutOfMemory.into()));
        }
        // SAFETY: the buffer is `size` bytes long and nobody else has it.
        unsafe { buffer.write_bytes(0, size) };
        let mut done = 0;
        let mut result = 0;
        while done < length && result >= 0 {
            let n = (length - done).min(PART);
            let at = offset + u64::from(done);
            // SAFETY: `n` is at most `size`, and the bytes were set above.
            let part = unsafe { std::slice::from_raw_parts_mut(buffer.cast::<u8>(), n as usize) };
            result = match shared.provider.read(&path, at, part) {
                // SAFETY: the buffer holds the `n` bytes of the file at `at`.
                Ok(()) => unsafe { (shared.library.write_data)(context, &stream, buffer, at, n) },
                Err(e) => answer(Err(e)),
            };
            done += n;
        }
        // SAFETY: allocated above and not used again.
        unsafe { (shared.library.free)(buffer) };
        result
    }

    /// Refuses what would change a file; only that is asked about.
    unsafe extern "system" fn refuse(
        _data: *const PRJ_CALLBACK_DATA,
        _is_dir: bool,
        _what: PRJ_NOTIFICATION,
        _to: PCWSTR,
        _parameters: *mut PRJ_NOTIFICATION_PARAMETERS,
    ) -> HRESULT {
        hresult(ERROR_WRITE_PROTECT)
    }

    /// A folder that shows the files of a [`Provider`]; dropping it stops
    /// that. What was read stays in the folder unless it is deleted before.
    pub struct Projection {
        root: PathBuf,
        context: Context,
        shared: *mut Shared,
    }

    // SAFETY: the context may be used from any thread, and `Shared` is made
    // of parts that may too.
    unsafe impl Send for Projection {}
    // SAFETY: as above.
    unsafe impl Sync for Projection {}

    impl Projection {
        /// Shows the files of `provider` in the empty folder `root`, an
        /// absolute path.
        pub fn start(root: &Path, provider: Arc<dyn Provider>) -> io::Result<Self> {
            let library = library()?;
            let folder = root.to_owned();
            let root: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
            let mut instance = GUID::default();
            // SAFETY: writes one GUID.
            check(unsafe { CoCreateGuid(&mut instance) })?;
            // SAFETY: the path ends with NUL; the others may be null.
            check(unsafe { (library.mark)(root.as_ptr(), null(), null(), &instance) })?;
            let callbacks = PRJ_CALLBACKS {
                StartDirectoryEnumerationCallback: Some(start_listing),
                EndDirectoryEnumerationCallback: Some(end_listing),
                GetDirectoryEnumerationCallback: Some(continue_listing),
                GetPlaceholderInfoCallback: Some(give_item),
                GetFileDataCallback: Some(give_data),
                QueryFileNameCallback: None,
                NotificationCallback: Some(refuse),
                CancelCommandCallback: None,
            };
            let mut everywhere = PRJ_NOTIFICATION_MAPPING {
                NotificationBitMask: PRJ_NOTIFY_PRE_DELETE
                    | PRJ_NOTIFY_PRE_RENAME
                    | PRJ_NOTIFY_PRE_SET_HARDLINK
                    | PRJ_NOTIFY_FILE_PRE_CONVERT_TO_FULL,
                NotificationRoot: w!(""),
            };
            let options = PRJ_STARTVIRTUALIZING_OPTIONS {
                NotificationMappings: &mut everywhere,
                NotificationMappingsCount: 1,
                ..Default::default()
            };
            let shared = Box::into_raw(Box::new(Shared {
                library,
                provider,
                listings: Mutex::default(),
            }));
            let mut context = null_mut();
            // SAFETY: everything pointed to lives until the call returns, and
            // `shared` until the projection is stopped.
            let started = check(unsafe {
                (library.start)(
                    root.as_ptr(),
                    &callbacks,
                    shared.cast(),
                    &options,
                    &mut context,
                )
            });
            if let Err(e) = started {
                // SAFETY: made above, and nothing was started that has it.
                drop(unsafe { Box::from_raw(shared) });
                return Err(e);
            }
            Ok(Projection {
                root: folder,
                context,
                shared,
            })
        }

        /// Whether something was done to `path` on the disk after it was read
        /// there. Newer programs delete files in a way that the system does
        /// not ask about, and anyone may clear the read-only mark.
        pub fn changed(&self, path: &str) -> bool {
            const CHANGED: PRJ_FILE_STATE =
                PRJ_FILE_STATE_TOMBSTONE | PRJ_FILE_STATE_DIRTY_PLACEHOLDER | PRJ_FILE_STATE_FULL;
            let path = self.root.join(path);
            let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            let mut state = 0;
            // SAFETY: `shared` lives as long as the projection, the path ends
            // with NUL, and one state is written.
            let result = unsafe { ((*self.shared).library.state)(path.as_ptr(), &mut state) };
            // A deleted file is only marked, and cannot be opened.
            let gone = [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND];
            gone.map(hresult).contains(&result) || (result >= 0 && state & CHANGED != 0)
        }

        /// Takes what was read of `path` off the disk; it will be asked for
        /// again. A folder must have nothing left in it.
        pub fn delete(&self, path: &str) -> io::Result<()> {
            let path = wide(path);
            // SAFETY: `shared` lives as long as the projection.
            let library = unsafe { (*self.shared).library };
            // SAFETY: the path ends with NUL and the cause may be null.
            let result = unsafe {
                (library.delete)(
                    self.context,
                    path.as_ptr(),
                    PRJ_UPDATE_ALLOW_DIRTY_METADATA
                        | PRJ_UPDATE_ALLOW_DIRTY_DATA
                        | PRJ_UPDATE_ALLOW_TOMBSTONE
                        | PRJ_UPDATE_ALLOW_READ_ONLY,
                    null_mut(),
                )
            };
            // It may never have got there.
            if [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND]
                .map(hresult)
                .contains(&result)
            {
                return Ok(());
            }
            check(result)
        }
    }

    impl Drop for Projection {
        fn drop(&mut self) {
            // SAFETY: started in `start` and stopped once; it waits for
            // running callbacks, after which nothing has `shared`.
            unsafe {
                ((*self.shared).library.stop)(self.context);
                drop(Box::from_raw(self.shared));
            }
        }
    }
}
