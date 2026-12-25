//! Point 8.2 : PTY PC ConPTY (Windows), proprietaire = processus pont
//! session utilisateur, jamais Eve Core service session 0 ni la prod
//! v5. Aucune fenetre visible : le shell est attache au pseudoconsole,
//! pas a une console Win32. Scrollback anneau borne, sortie en canal
//! borne (backpressure tuyau), arbre tue a la fermeture (job object
//! KILL_ON_JOB_CLOSE : zero orphelin meme si le pont meurt).
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};

pub const PC_SCROLLBACK_BYTES: usize = 256 * 1024;
const OUTPUT_QUEUE: usize = 64;

#[derive(Default)]
struct Scrollback {
    bytes: Vec<u8>,
    dropped: u64,
}

impl Scrollback {
    fn push(&mut self, data: &[u8]) {
        self.bytes.extend_from_slice(data);
        if self.bytes.len() > PC_SCROLLBACK_BYTES {
            let excess = self.bytes.len() - PC_SCROLLBACK_BYTES;
            self.bytes.drain(..excess);
            self.dropped += excess as u64;
        }
    }
}

/// Session ConPTY vivante cote pont. Non-Windows : spawn refuse
/// honnetement (le pont PC ne tourne que sur le PC Windows).
pub struct PcPtySession {
    pid: u32,
    cols: u16,
    rows: u16,
    scrollback: Arc<Mutex<Scrollback>>,
    output_rx: mpsc::Receiver<Vec<u8>>,
    #[cfg(windows)]
    inner: Option<win::Inner>,
    #[cfg(not(windows))]
    _never: std::marker::PhantomData<()>,
}

impl PcPtySession {
    pub fn spawn(cols: u16, rows: u16) -> Result<Self, String> {
        #[cfg(windows)]
        {
            let win::Spawned {
                inner,
                output_rx,
                scrollback,
            } = win::spawn(cols, rows)?;
            Ok(Self {
                pid: inner.pid,
                cols,
                rows,
                scrollback,
                output_rx,
                inner: Some(inner),
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (cols, rows);
            Err("PTY PC ConPTY : Windows uniquement".into())
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
    pub fn cols(&self) -> u16 {
        self.cols
    }
    pub fn rows(&self) -> u16 {
        self.rows
    }
    pub fn scrollback(&self) -> (Vec<u8>, u64) {
        let sb = self.scrollback.lock().unwrap();
        (sb.bytes.clone(), sb.dropped)
    }
    pub fn scrollback_len(&self) -> (usize, u64) {
        let sb = self.scrollback.lock().unwrap();
        (sb.bytes.len(), sb.dropped)
    }
    /// Sortie en attente (chunks bruts, ordre preserve).
    pub fn drain_output(&mut self) -> Vec<Vec<u8>> {
        let mut chunks = Vec::new();
        while let Ok(chunk) = self.output_rx.try_recv() {
            chunks.push(chunk);
        }
        chunks
    }
    pub fn write(&mut self, data: &[u8]) -> Result<(), String> {
        #[cfg(windows)]
        {
            self.inner
                .as_mut()
                .ok_or("session ConPTY fermee")?
                .write(data)
        }
        #[cfg(not(windows))]
        {
            let _ = data;
            Err("PTY PC ConPTY : Windows uniquement".into())
        }
    }
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<(), String> {
        #[cfg(windows)]
        {
            self.inner
                .as_mut()
                .ok_or("session ConPTY fermee")?
                .resize(cols, rows)?;
            self.cols = cols;
            self.rows = rows;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = (cols, rows);
            Err("PTY PC ConPTY : Windows uniquement".into())
        }
    }
    pub fn try_exit(&mut self) -> Option<i32> {
        #[cfg(windows)]
        {
            self.inner.as_mut().and_then(|i| i.try_exit())
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
    /// Ferme le shell et son arbre, rend le code de sortie si connu.
    pub fn close(&mut self) -> Option<i32> {
        #[cfg(windows)]
        {
            self.inner.take().and_then(|mut i| i.close())
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
}

impl Drop for PcPtySession {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

pub type PcPtySessions = HashMap<String, PcPtySession>;

#[cfg(windows)]
mod win {
    use super::{Scrollback, OUTPUT_QUEUE};
    use std::ffi::c_void;
    use std::sync::{mpsc, Arc, Mutex};

    type Handle = *mut c_void;
    type HpcOn = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Coord {
        x: i16,
        y: i16,
    }
    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        descriptor: *mut c_void,
        inherit: i32,
    }
    #[repr(C)]
    struct StartupInfoW {
        cb: u32,
        reserved: *mut u16,
        desktop: *mut u16,
        title: *mut u16,
        x: u32,
        y: u32,
        x_size: u32,
        y_size: u32,
        x_count_chars: u32,
        y_count_chars: u32,
        fill_attribute: u32,
        flags: u32,
        show_window: u16,
        reserved2: u16,
        reserved2_ptr: *mut u8,
        std_input: Handle,
        std_output: Handle,
        std_error: Handle,
    }
    #[repr(C)]
    struct StartupInfoExW {
        startup: StartupInfoW,
        attribute_list: *mut c_void,
    }
    #[repr(C)]
    struct ProcessInformation {
        process: Handle,
        thread: Handle,
        process_id: u32,
        thread_id: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct JobBasicLimit {
        per_process_user_time: i64,
        per_job_user_time: i64,
        limit_flags: u32,
        min_working_set: usize,
        max_working_set: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_ops: u64,
        write_ops: u64,
        other_ops: u64,
        read_bytes: u64,
        write_bytes: u64,
        other_bytes: u64,
    }
    #[repr(C)]
    #[derive(Default)]
    struct JobExtendedLimit {
        basic: JobBasicLimit,
        io: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }

    const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
    const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
    const JOB_EXTENDED_LIMIT_CLASS: u32 = 9;
    const WAIT_OBJECT_0: u32 = 0;
    const STILL_ACTIVE: u32 = 259;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreatePipe(
            read: *mut Handle,
            write: *mut Handle,
            attrs: *mut SecurityAttributes,
            size: u32,
        ) -> i32;
        fn CreatePseudoConsole(
            size: Coord,
            input: Handle,
            output: Handle,
            flags: u32,
            pseudo: *mut HpcOn,
        ) -> i32;
        fn ResizePseudoConsole(pseudo: HpcOn, size: Coord) -> i32;
        fn ClosePseudoConsole(pseudo: HpcOn);
        fn InitializeProcThreadAttributeList(
            list: *mut c_void,
            count: u32,
            flags: u32,
            size: *mut usize,
        ) -> i32;
        fn UpdateProcThreadAttribute(
            list: *mut c_void,
            flags: u32,
            attribute: usize,
            value: *mut c_void,
            size: usize,
            previous: *mut c_void,
            return_size: *mut usize,
        ) -> i32;
        fn DeleteProcThreadAttributeList(list: *mut c_void);
        fn CreateProcessW(
            app: *const u16,
            cmd: *mut u16,
            proc_attrs: *mut SecurityAttributes,
            thread_attrs: *mut SecurityAttributes,
            inherit: i32,
            flags: u32,
            env: *mut c_void,
            cwd: *const u16,
            startup: *mut StartupInfoExW,
            info: *mut ProcessInformation,
        ) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
        fn WriteFile(
            handle: Handle,
            buf: *const u8,
            len: u32,
            written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn ReadFile(
            handle: Handle,
            buf: *mut u8,
            len: u32,
            read: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
        fn GetExitCodeProcess(handle: Handle, code: *mut u32) -> i32;
        fn TerminateProcess(handle: Handle, code: u32) -> i32;
        fn CreateJobObjectW(attrs: *mut SecurityAttributes, name: *const u16) -> Handle;
        fn SetInformationJobObject(job: Handle, class: u32, info: *mut c_void, len: u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn GetLastError() -> u32;
    }

    fn last_err(what: &str) -> String {
        // SAFETY: aucun pointeur, lu juste apres l'appel Win32 en echec.
        format!("{what} echoue (GetLastError={})", unsafe { GetLastError() })
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub struct Inner {
        pub pid: u32,
        pseudo: HpcOn,
        input_write: Handle,
        process: Handle,
        job: Handle,
        reader: Option<std::thread::JoinHandle<()>>,
    }
    // SAFETY: handles Win32 possedes par cette session seule, acces
    // serialise par &mut (ecriture/resize/close), jamais partages en
    // &Inner entre threads (pas de Sync) ; le lecteur possede son tuyau.
    unsafe impl Send for Inner {}

    pub struct Spawned {
        pub inner: Inner,
        pub output_rx: mpsc::Receiver<Vec<u8>>,
        pub scrollback: Arc<Mutex<Scrollback>>,
    }

    pub fn spawn(cols: u16, rows: u16) -> Result<Spawned, String> {
        // SAFETY: chaque handle cree est verifie et ferme exactement une
        // fois sur chaque chemin d'erreur (cleanup) ou transfere a Inner /
        // au thread lecteur (output_read) ; structs repr(C) zero-init avec
        // cb/taille exacts, cmd wide NUL-termine mutable (CreateProcessW
        // peut y ecrire), liste d'attributs a la taille retournee par
        // l'API (0 refuse), dims bornees par parse_dims (i16 sans wrap).
        unsafe {
            let (mut input_read, mut input_write): (Handle, Handle) =
                (std::ptr::null_mut(), std::ptr::null_mut());
            let (mut output_read, mut output_write): (Handle, Handle) =
                (std::ptr::null_mut(), std::ptr::null_mut());
            if CreatePipe(&mut input_read, &mut input_write, std::ptr::null_mut(), 0) == 0 {
                return Err(last_err("CreatePipe entree ConPTY"));
            }
            if CreatePipe(&mut output_read, &mut output_write, std::ptr::null_mut(), 0) == 0 {
                CloseHandle(input_read);
                CloseHandle(input_write);
                return Err(last_err("CreatePipe sortie ConPTY"));
            }
            let mut pseudo: HpcOn = std::ptr::null_mut();
            let hr = CreatePseudoConsole(
                Coord {
                    x: cols as i16,
                    y: rows as i16,
                },
                input_read,
                output_write,
                0,
                &mut pseudo,
            );
            // Le pseudoconsole duplique ses extremites.
            CloseHandle(input_read);
            CloseHandle(output_write);
            if hr != 0 {
                CloseHandle(input_write);
                CloseHandle(output_read);
                return Err(format!("CreatePseudoConsole echoue (HRESULT={hr:#x})"));
            }

            let mut attr_size: usize = 0;
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut attr_size);
            let mut attr_buf = vec![0u8; attr_size];
            let attr_list = attr_buf.as_mut_ptr() as *mut c_void;
            let cleanup = |input_write: Handle, output_read: Handle, pseudo: HpcOn| {
                CloseHandle(input_write);
                CloseHandle(output_read);
                ClosePseudoConsole(pseudo);
            };
            if attr_size == 0 {
                cleanup(input_write, output_read, pseudo);
                return Err(last_err("InitializeProcThreadAttributeList taille"));
            }
            if InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) == 0 {
                cleanup(input_write, output_read, pseudo);
                return Err(last_err("InitializeProcThreadAttributeList"));
            }
            if UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                pseudo,
                std::mem::size_of::<HpcOn>(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) == 0
            {
                DeleteProcThreadAttributeList(attr_list);
                cleanup(input_write, output_read, pseudo);
                return Err(last_err("UpdateProcThreadAttribute ConPTY"));
            }

            let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
            let shell = format!(r"{system_root}\System32\WindowsPowerShell\v1.0\powershell.exe");
            let mut cmd = wide(&format!("\"{shell}\" -NoLogo -NoProfile"));
            let mut startup: StartupInfoExW = std::mem::zeroed();
            startup.startup.cb = std::mem::size_of::<StartupInfoExW>() as u32;
            // Sans ceci, le shell herite des handles console du pont :
            // le prompt fuit dans le log du pont au lieu du tuyau
            // ConPTY (prouve en live isole 25/12). Handles invalides :
            // seul le pseudoconsole fait foi, aucune fenetre.
            startup.startup.flags = 0x0000_0100; // STARTF_USESTDHANDLES
            startup.startup.std_input = -1isize as Handle;
            startup.startup.std_output = -1isize as Handle;
            startup.startup.std_error = -1isize as Handle;
            startup.attribute_list = attr_list;
            let mut info: ProcessInformation = std::mem::zeroed();
            let ok = CreateProcessW(
                std::ptr::null(),
                cmd.as_mut_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
                EXTENDED_STARTUPINFO_PRESENT,
                std::ptr::null_mut(),
                std::ptr::null(),
                &mut startup,
                &mut info,
            );
            DeleteProcThreadAttributeList(attr_list);
            if ok == 0 {
                let e = last_err("CreateProcessW shell ConPTY");
                cleanup(input_write, output_read, pseudo);
                return Err(e);
            }
            CloseHandle(info.thread);

            // Job kill-on-close : si le pont meurt, l'arbre shell meurt
            // avec lui (zero orphelin). Echec job = fermeture propre.
            let job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
            if job.is_null() {
                TerminateProcess(info.process, 1);
                CloseHandle(info.process);
                cleanup(input_write, output_read, pseudo);
                return Err(last_err("CreateJobObjectW ConPTY"));
            }
            let mut limits = JobExtendedLimit::default();
            limits.basic.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job,
                JOB_EXTENDED_LIMIT_CLASS,
                &mut limits as *mut _ as *mut c_void,
                std::mem::size_of::<JobExtendedLimit>() as u32,
            ) == 0
                || AssignProcessToJobObject(job, info.process) == 0
            {
                let e = last_err("job ConPTY kill-on-close");
                TerminateProcess(info.process, 1);
                CloseHandle(job);
                CloseHandle(info.process);
                cleanup(input_write, output_read, pseudo);
                return Err(e);
            }

            let scrollback = Arc::new(Mutex::new(Scrollback::default()));
            let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(OUTPUT_QUEUE);
            let reader_sb = scrollback.clone();
            let output_handle = output_read as usize;
            let reader = std::thread::spawn(move || {
                let handle = output_handle as Handle;
                let mut buf = [0u8; 8192];
                loop {
                    let mut read: u32 = 0;
                    let ok = ReadFile(
                        handle,
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        &mut read,
                        std::ptr::null_mut(),
                    );
                    if ok == 0 || read == 0 {
                        break;
                    }
                    let chunk = buf[..read as usize].to_vec();
                    reader_sb.lock().unwrap().push(&chunk);
                    if tx.send(chunk).is_err() {
                        break;
                    }
                }
                CloseHandle(handle);
            });

            Ok(Spawned {
                inner: Inner {
                    pid: info.process_id,
                    pseudo,
                    input_write,
                    process: info.process,
                    job,
                    reader: Some(reader),
                },
                output_rx: rx,
                scrollback,
            })
        }
    }

    impl Inner {
        pub fn write(&mut self, data: &[u8]) -> Result<(), String> {
            // SAFETY: input_write possede par la session ; data slice
            // valide pendant l'appel, longueur bornee en amont
            // (MAX_INPUT_BYTES), written pointeur local valide.
            unsafe {
                let mut offset = 0;
                while offset < data.len() {
                    let mut written: u32 = 0;
                    let ok = WriteFile(
                        self.input_write,
                        data[offset..].as_ptr(),
                        (data.len() - offset) as u32,
                        &mut written,
                        std::ptr::null_mut(),
                    );
                    if ok == 0 || written == 0 {
                        return Err(last_err("WriteFile entree ConPTY"));
                    }
                    offset += written as usize;
                }
                Ok(())
            }
        }
        pub fn resize(&mut self, cols: u16, rows: u16) -> Result<(), String> {
            // SAFETY: pseudo possede ; dims bornees par parse_dims
            // (cols 20-300, rows 5-100), cast i16 sans wrap.
            let hr = unsafe {
                ResizePseudoConsole(
                    self.pseudo,
                    Coord {
                        x: cols as i16,
                        y: rows as i16,
                    },
                )
            };
            if hr != 0 {
                return Err(format!("ResizePseudoConsole echoue (HRESULT={hr:#x})"));
            }
            Ok(())
        }
        pub fn try_exit(&mut self) -> Option<i32> {
            // SAFETY: process possede par la session (null apres close :
            // WaitForSingleObject echoue, retour None) ; code local valide.
            unsafe {
                if WaitForSingleObject(self.process, 0) != WAIT_OBJECT_0 {
                    return None;
                }
                let mut code: u32 = 0;
                if GetExitCodeProcess(self.process, &mut code) != 0 && code != STILL_ACTIVE {
                    Some(code as i32)
                } else {
                    Some(0)
                }
            }
        }
        pub fn close(&mut self) -> Option<i32> {
            if self.process.is_null() {
                return None; // deja ferme : aucun double CloseHandle
            }
            // SAFETY: handles possedes par cette session, nulles apres
            // fermeture (close idempotent) ; lecteur joint apres
            // ClosePseudoConsole, qui termine son ReadFile.
            unsafe {
                if self.try_exit().is_none() {
                    TerminateProcess(self.process, 1);
                    WaitForSingleObject(self.process, 5000);
                }
                let code = self.try_exit();
                CloseHandle(std::mem::replace(
                    &mut self.input_write,
                    std::ptr::null_mut(),
                ));
                ClosePseudoConsole(std::mem::replace(&mut self.pseudo, std::ptr::null_mut()));
                CloseHandle(std::mem::replace(&mut self.job, std::ptr::null_mut()));
                CloseHandle(std::mem::replace(&mut self.process, std::ptr::null_mut()));
                if let Some(reader) = self.reader.take() {
                    let _ = reader.join();
                }
                code
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn close_idempotent_handles_nulles() {
            let mut inner = Inner {
                pid: 0,
                pseudo: std::ptr::null_mut(),
                input_write: std::ptr::null_mut(),
                process: std::ptr::null_mut(),
                job: std::ptr::null_mut(),
                reader: None,
            };
            assert_eq!(inner.close(), None);
            assert_eq!(inner.close(), None);
            assert!(inner.process.is_null() && inner.pseudo.is_null());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrollback_anneau_borne() {
        let mut sb = Scrollback::default();
        sb.push(&vec![b'a'; PC_SCROLLBACK_BYTES + 10]);
        assert_eq!(sb.bytes.len(), PC_SCROLLBACK_BYTES);
        assert_eq!(sb.dropped, 10);
    }
}
