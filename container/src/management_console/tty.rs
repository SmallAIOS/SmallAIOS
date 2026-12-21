// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Bounded, byte-oriented console input on a real Unix terminal.

use smallaios_auth::console_login::{ConsoleSink, ConsoleSource, LineOptions, ReadError};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, RawFd};

const POLL_INTERVAL_MS: libc::c_int = 100;

pub(super) struct TtySource {
    // Keep the terminal secure before prompts and between reads. This field
    // also drops before `input`, so its saved descriptor remains valid.
    terminal_mode: TerminalMode,
    input: File,
    echo: File,
    closed: bool,
}

pub(super) struct TtySink {
    output: File,
}

/// Refuse redirected input or output, including pipes attached to a process
/// which happens to retain a controlling terminal.
pub(super) fn open() -> io::Result<(TtySource, TtySink)> {
    require_tty(libc::STDIN_FILENO)?;
    require_tty(libc::STDOUT_FILENO)?;
    // SAFETY: borrow the process standard descriptors only long enough to
    // duplicate them; the resulting File values own only the duplicates.
    let input = unsafe { BorrowedFd::borrow_raw(libc::STDIN_FILENO) }.try_clone_to_owned()?;
    // SAFETY: as above, for the standard output descriptor.
    let output = unsafe { BorrowedFd::borrow_raw(libc::STDOUT_FILENO) }.try_clone_to_owned()?;
    from_files(File::from(input), File::from(output))
}

fn require_tty(fd: RawFd) -> io::Result<()> {
    // SAFETY: isatty checks a descriptor without taking ownership.
    if unsafe { libc::isatty(fd) } == 1 {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "management console requires terminal input and output",
        ))
    }
}

fn from_files(input: File, output: File) -> io::Result<(TtySource, TtySink)> {
    require_tty(input.as_raw_fd())?;
    require_tty(output.as_raw_fd())?;
    let echo = output.try_clone()?;
    // Auth helpers print a password prompt before calling read_line. Waiting
    // until that read to suppress echo exposes prompt-gap/typeahead passwords.
    // Preserve normal output processing for banners between interactive reads.
    let terminal_mode = TerminalMode::enter(input.as_raw_fd(), true)?;
    Ok((
        TtySource {
            terminal_mode,
            input,
            echo,
            closed: false,
        },
        TtySink { output },
    ))
}

/// Restore even during unwinding or early return. Normal completion explicitly
/// restores first, so a restoration failure can be reported to the caller.
struct TerminalMode {
    fd: RawFd,
    saved: libc::termios,
    restored: bool,
}

impl TerminalMode {
    fn enter(fd: RawFd, preserve_output: bool) -> io::Result<Self> {
        let mut saved = std::mem::MaybeUninit::<libc::termios>::uninit();
        // SAFETY: tcgetattr initializes the complete termios on success.
        if unsafe { libc::tcgetattr(fd, saved.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: tcgetattr succeeded above.
        let saved = unsafe { saved.assume_init() };
        let mut mode = Self {
            fd,
            saved,
            restored: false,
        };
        let mut active = mode.saved;
        // SAFETY: active is initialized and exclusively borrowed.
        unsafe { libc::cfmakeraw(&mut active) };
        if preserve_output {
            active.c_oflag = mode.saved.c_oflag;
        }
        // No input translation, signal handling, flow control, canonical
        // buffering, or terminal-generated echo. The adapter owns editing.
        active.c_iflag &= !(libc::IXOFF | libc::IXANY);
        active.c_lflag &= !(libc::ECHOE | libc::ECHOK | libc::ECHOCTL | libc::ECHOKE);
        active.c_cc[libc::VMIN] = 1;
        active.c_cc[libc::VTIME] = 0;
        if let Err(err) = set_attributes(fd, &active) {
            let _ = mode.restore();
            return Err(err);
        }
        Ok(mode)
    }

    fn restore(&mut self) -> io::Result<()> {
        if !self.restored {
            set_attributes(self.fd, &self.saved)?;
            self.restored = true;
        }
        Ok(())
    }
}

impl Drop for TerminalMode {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn set_attributes(fd: RawFd, attrs: &libc::termios) -> io::Result<()> {
    loop {
        // SAFETY: attrs is valid; tcsetattr does not retain its pointer.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, attrs) } == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

impl TtySource {
    /// A typed Ctrl-D ends one prompt, while a disconnected terminal ends the
    /// console. Login helpers collapse errors, so retain this distinction.
    pub(super) fn is_closed(&self) -> bool {
        self.closed
    }

    /// `activity(false)` runs before every bounded poll; `activity(true)` runs
    /// for every received byte, before editing or accepting it. Returning an
    /// error from either callback discards the partial line and restores the
    /// secure console baseline, allowing idle expiry without a newline. The
    /// original host terminal mode is restored only when this source drops.
    pub(super) fn read_line_with_activity(
        &mut self,
        dst: &mut Vec<u8>,
        opts: LineOptions,
        mut activity: impl FnMut(bool) -> Result<(), ReadError>,
    ) -> Result<usize, ReadError> {
        discard(dst);
        if self.closed {
            return Err(ReadError::Eof);
        }
        let mut mode = TerminalMode::enter(self.input.as_raw_fd(), false).map_err(|_| {
            self.closed = true;
            ReadError::Io("cannot configure console terminal")
        })?;
        let result = self.read_edited_line(dst, opts, &mut activity);
        let restored = mode.restore();
        if restored.is_err() {
            self.closed = true;
            discard(dst);
            return Err(ReadError::Io("cannot restore console terminal"));
        }
        if result.is_err() {
            discard(dst);
        }
        result
    }

    fn read_edited_line(
        &mut self,
        dst: &mut Vec<u8>,
        opts: LineOptions,
        activity: &mut impl FnMut(bool) -> Result<(), ReadError>,
    ) -> Result<usize, ReadError> {
        let mut overflow = false;
        loop {
            activity(false)?;
            let mut poll_fd = libc::pollfd {
                fd: self.input.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: poll_fd is valid for the single entry passed to poll.
            let ready = unsafe { libc::poll(&mut poll_fd, 1, POLL_INTERVAL_MS) };
            if ready < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return self.io_failure("cannot poll console terminal");
            }
            if ready == 0 {
                continue;
            }
            if poll_fd.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                return self.io_failure("console terminal failed");
            }
            if poll_fd.revents & libc::POLLIN == 0 {
                if poll_fd.revents & libc::POLLHUP != 0 {
                    self.closed = true;
                    return Err(ReadError::Eof);
                }
                return self.io_failure("unexpected console poll result");
            }
            let mut byte = [0];
            match self.input.read(&mut byte) {
                Ok(0) => {
                    self.closed = true;
                    return Err(ReadError::Eof);
                }
                Ok(_) => (),
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue;
                }
                Err(_) => return self.io_failure("cannot read console terminal"),
            }
            activity(true)?;
            let byte = byte[0];
            if byte == b'\r' || byte == b'\n' {
                if opts.echo {
                    self.echo_bytes(b"\r\n")?;
                }
                return if overflow {
                    Err(ReadError::Io("console line exceeds maximum length"))
                } else {
                    Ok(dst.len())
                };
            }
            if !opts.raw {
                match byte {
                    0x03 => return Err(ReadError::Aborted),
                    0x04 if overflow => {
                        return Err(ReadError::Io("console line exceeds maximum length"));
                    }
                    0x04 if dst.is_empty() => return Err(ReadError::Eof),
                    0x04 => continue,
                    // Overflow is sticky: editing cannot turn a discarded
                    // suffix into an accepted, silently truncated password.
                    _ if overflow => continue,
                    0x08 | 0x7f => {
                        if dst.pop().is_some() && opts.echo {
                            self.echo_bytes(b"\x08 \x08")?;
                        }
                        continue;
                    }
                    0x15 => {
                        if opts.echo {
                            for _ in 0..dst.len() {
                                self.echo_bytes(b"\x08 \x08")?;
                            }
                        }
                        discard(dst);
                        continue;
                    }
                    _ => (),
                }
            }
            if overflow {
                continue;
            }
            if dst.len() == opts.max_len {
                overflow = true;
                discard(dst);
                continue;
            }
            dst.push(byte);
            if opts.echo {
                self.echo_bytes(&[byte])?;
            }
        }
    }

    fn echo_bytes(&mut self, bytes: &[u8]) -> Result<(), ReadError> {
        self.echo.write_all(bytes).map_err(|_| {
            self.closed = true;
            ReadError::Io("cannot echo to console terminal")
        })
    }

    fn io_failure<T>(&mut self, message: &'static str) -> Result<T, ReadError> {
        self.closed = true;
        Err(ReadError::Io(message))
    }
}

impl Drop for TtySource {
    fn drop(&mut self) {
        // Restore while the owned input descriptor is still open. The guard's
        // Drop makes one final best-effort attempt if this restoration fails.
        let _ = self.terminal_mode.restore();
    }
}

impl ConsoleSource for TtySource {
    fn read_line(&mut self, dst: &mut Vec<u8>, opts: LineOptions) -> Result<usize, ReadError> {
        self.read_line_with_activity(dst, opts, |_| Ok(()))
    }
}

impl ConsoleSink for TtySink {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        self.output
            .write_all(bytes)
            .map_err(|_| "cannot write to console terminal")
    }
}

fn discard(dst: &mut Vec<u8>) {
    dst.fill(0);
    dst.clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    struct Pty {
        master: File,
        observer: File,
        source: TtySource,
        sink: TtySink,
        original: libc::termios,
    }

    fn pty() -> Pty {
        let mut master = -1;
        let mut slave = -1;
        // SAFETY: both descriptor outputs are valid and optional arguments
        // are null. On success each returned descriptor has one File owner.
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            },
            0
        );
        // SAFETY: openpty returned these fresh owned descriptors.
        let master = unsafe { File::from_raw_fd(master) };
        // SAFETY: as above, for the slave descriptor.
        let observer = unsafe { File::from_raw_fd(slave) };
        let original = attrs(&observer);
        let (source, sink) =
            from_files(observer.try_clone().unwrap(), observer.try_clone().unwrap()).unwrap();
        assert_secure_baseline(&observer);
        Pty {
            master,
            observer,
            source,
            sink,
            original,
        }
    }

    fn attrs(file: &File) -> libc::termios {
        let mut value = std::mem::MaybeUninit::uninit();
        // SAFETY: the buffer is writable and initialized on success.
        assert_eq!(
            unsafe { libc::tcgetattr(file.as_raw_fd(), value.as_mut_ptr()) },
            0
        );
        // SAFETY: tcgetattr succeeded.
        unsafe { value.assume_init() }
    }

    fn assert_restored(file: &File, before: libc::termios) {
        let after = attrs(file);
        assert_eq!(after.c_iflag, before.c_iflag);
        assert_eq!(after.c_oflag, before.c_oflag);
        assert_eq!(after.c_cflag, before.c_cflag);
        // BSD kernels may set this transient reprocessing flag when restoring
        // canonical mode; it is not an application-selected terminal mode.
        assert_eq!(
            after.c_lflag & !libc::PENDIN,
            before.c_lflag & !libc::PENDIN
        );
        assert_eq!(after.c_cc, before.c_cc);
        assert_eq!(after.c_ispeed, before.c_ispeed);
        assert_eq!(after.c_ospeed, before.c_ospeed);
    }

    fn assert_secure_baseline(file: &File) {
        let flags = attrs(file).c_lflag;
        assert_eq!(
            flags & (libc::ECHO | libc::ECHONL | libc::ICANON | libc::ISIG | libc::IEXTEN),
            0
        );
    }

    fn assert_original_restored(pty: Pty) {
        drop(pty.source);
        assert_restored(&pty.observer, pty.original);
    }

    fn available_output(master: &mut File) -> Vec<u8> {
        let mut output = Vec::new();
        loop {
            let mut fd = libc::pollfd {
                fd: master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: fd names the single valid pollfd entry.
            let result = unsafe { libc::poll(&mut fd, 1, 20) };
            assert!(result >= 0);
            if result == 0 {
                return output;
            }
            let mut bytes = [0; 512];
            let count = master.read(&mut bytes).unwrap();
            assert!(count > 0);
            output.extend_from_slice(&bytes[..count]);
        }
    }

    fn scripted_read(
        pty: &mut Pty,
        dst: &mut Vec<u8>,
        opts: LineOptions,
        input: &[u8],
    ) -> Result<usize, ReadError> {
        let mut sent = false;
        let started = std::time::Instant::now();
        pty.source.read_line_with_activity(dst, opts, |_| {
            if started.elapsed() > std::time::Duration::from_secs(3) {
                return Err(ReadError::Io("test input timed out"));
            }
            if !sent {
                sent = true;
                pty.master.write_all(input).unwrap();
            }
            Ok(())
        })
    }

    #[test]
    fn password_edits_without_any_echo_and_restores_secure_baseline() {
        let mut pty = pty();
        let before = attrs(&pty.observer);
        let mut dst = Vec::new();
        assert_eq!(
            scripted_read(
                &mut pty,
                &mut dst,
                LineOptions::password(),
                b"ab\x7fc\x15secx\x08ret\n"
            ),
            Ok(6)
        );
        assert_eq!(dst, b"secret");
        assert!(available_output(&mut pty.master).is_empty());
        assert_restored(&pty.observer, before);
        assert_original_restored(pty);
    }

    #[test]
    fn visible_edits_and_sink_output_work_after_password_read() {
        let mut pty = pty();
        let mut dst = Vec::new();
        scripted_read(&mut pty, &mut dst, LineOptions::password(), b"secret\n").unwrap();
        pty.sink.write_bytes(b"username: ").unwrap();
        scripted_read(
            &mut pty,
            &mut dst,
            LineOptions::default(),
            b"ab\x7fc\x15ok\r",
        )
        .unwrap();
        assert_eq!(dst, b"ok");
        assert_eq!(
            available_output(&mut pty.master),
            b"username: ab\x08 \x08c\x08 \x08\x08 \x08ok\r\n"
        );
    }

    #[test]
    fn abort_and_typed_eof_restore_without_closing_the_terminal() {
        for (input, expected) in [
            (&b"partial\x03"[..], ReadError::Aborted),
            (&b"\x04"[..], ReadError::Eof),
        ] {
            let mut pty = pty();
            let before = attrs(&pty.observer);
            let mut dst = Vec::new();
            assert_eq!(
                scripted_read(&mut pty, &mut dst, LineOptions::password(), input),
                Err(expected)
            );
            assert!(dst.is_empty());
            assert!(!pty.source.is_closed());
            assert!(available_output(&mut pty.master).is_empty());
            assert_restored(&pty.observer, before);
            assert_original_restored(pty);
        }
    }

    #[test]
    fn ctrl_d_inside_a_line_is_ignored() {
        let mut pty = pty();
        let mut dst = Vec::new();
        assert_eq!(
            scripted_read(&mut pty, &mut dst, LineOptions::password(), b"a\x04b\n"),
            Ok(2)
        );
        assert_eq!(dst, b"ab");
    }

    #[test]
    fn raw_mode_preserves_controls_but_strips_newline() {
        let mut pty = pty();
        let mut dst = Vec::new();
        let opts = LineOptions {
            echo: false,
            raw: true,
            max_len: 32,
        };
        assert_eq!(
            scripted_read(&mut pty, &mut dst, opts, b"\x03\x04\x08\x7f\x15\x11\x13\n"),
            Ok(7)
        );
        assert_eq!(dst, b"\x03\x04\x08\x7f\x15\x11\x13");
        assert!(available_output(&mut pty.master).is_empty());
    }

    #[test]
    fn overflow_is_rejected_and_drained_through_newline() {
        let mut pty = pty();
        let before = attrs(&pty.observer);
        let mut dst = Vec::new();
        let opts = LineOptions {
            echo: false,
            raw: false,
            max_len: 3,
        };
        assert_eq!(
            scripted_read(&mut pty, &mut dst, opts, b"abcd\x15a\nnext\n"),
            Err(ReadError::Io("console line exceeds maximum length"))
        );
        assert!(dst.is_empty());
        assert!(!pty.source.is_closed());
        assert_restored(&pty.observer, before);
        assert_eq!(
            pty.source.read_line(&mut dst, LineOptions::password()),
            Ok(4)
        );
        assert_eq!(dst, b"next");
        assert!(available_output(&mut pty.master).is_empty());
        assert_original_restored(pty);
    }

    #[test]
    fn exact_and_zero_length_limits_are_honored() {
        let mut pty = pty();
        let mut dst = Vec::new();
        let mut opts = LineOptions {
            echo: false,
            raw: false,
            max_len: 3,
        };
        assert_eq!(scripted_read(&mut pty, &mut dst, opts, b"abc\n"), Ok(3));
        opts.max_len = 0;
        assert_eq!(scripted_read(&mut pty, &mut dst, opts, b"\n"), Ok(0));
        assert!(scripted_read(&mut pty, &mut dst, opts, b"a\n").is_err());
        assert!(dst.is_empty());
    }

    #[test]
    fn polls_without_input_allow_idle_expiry_and_restore() {
        let mut pty = pty();
        let before = attrs(&pty.observer);
        let mut polls = 0;
        let mut dst = Vec::new();
        let start = std::time::Instant::now();
        let result = pty
            .source
            .read_line_with_activity(&mut dst, LineOptions::password(), |key| {
                assert!(!key);
                polls += 1;
                if polls == 2 {
                    Err(ReadError::Io("session expired"))
                } else {
                    Ok(())
                }
            });
        assert_eq!(result, Err(ReadError::Io("session expired")));
        assert_eq!(polls, 2);
        assert!(start.elapsed() >= std::time::Duration::from_millis(90));
        assert!(!pty.source.is_closed());
        assert_restored(&pty.observer, before);
        assert_original_restored(pty);
    }

    #[test]
    fn activity_counts_every_control_byte_before_accepting_it() {
        let mut pty = pty();
        let before = attrs(&pty.observer);
        let mut sent = false;
        let mut keys = 0;
        let mut dst = Vec::new();
        let result = pty
            .source
            .read_line_with_activity(&mut dst, LineOptions::password(), |key| {
                if !sent {
                    sent = true;
                    pty.master.write_all(b"a\x7f\x1b[A\n").unwrap();
                }
                if key {
                    keys += 1;
                }
                if keys == 6 {
                    Err(ReadError::Io("session expired"))
                } else {
                    Ok(())
                }
            });
        assert_eq!(result, Err(ReadError::Io("session expired")));
        assert_eq!(keys, 6);
        assert!(dst.is_empty());
        assert!(available_output(&mut pty.master).is_empty());
        assert_restored(&pty.observer, before);
        assert_original_restored(pty);
    }

    #[test]
    fn callback_panic_also_restores_terminal() {
        let mut pty = pty();
        let before = attrs(&pty.observer);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pty.source
                .read_line_with_activity(&mut Vec::new(), LineOptions::password(), |_| {
                    panic!("synthetic callback panic")
                })
        }));
        assert!(result.is_err());
        assert_restored(&pty.observer, before);
        assert_original_restored(pty);
    }

    #[test]
    fn opening_secures_and_dropping_restores_without_a_read() {
        let pty = pty();
        // The fixture starts with echo enabled, so this checks an actual mode
        // change as well as construction/early-return restoration.
        assert_ne!(pty.original.c_lflag & libc::ECHO, 0);
        assert_secure_baseline(&pty.observer);
        assert_original_restored(pty);
    }

    #[test]
    fn first_boot_prompts_precede_password_reads_without_echo() {
        let mut pty = pty();
        let mut dst = Vec::new();
        for prompt in ["Set initial root password: ", "Confirm: "] {
            // Mirror first_boot_setup: print the prompt, let the operator
            // type, and only then begin the no-echo read.
            pty.sink.print(prompt).unwrap();
            pty.master.write_all(b"prompt-gap-secret\n").unwrap();
            assert_eq!(available_output(&mut pty.master), prompt.as_bytes());
            assert_eq!(
                pty.source.read_line(&mut dst, LineOptions::password()),
                Ok(17)
            );
            assert_eq!(dst, b"prompt-gap-secret");
            assert!(available_output(&mut pty.master).is_empty());
            assert_secure_baseline(&pty.observer);
        }
        assert_original_restored(pty);
    }

    #[test]
    fn username_to_password_typeahead_remains_silent() {
        let mut pty = pty();
        let mut dst = Vec::new();
        scripted_read(&mut pty, &mut dst, LineOptions::default(), b"root\nqueued").unwrap();
        assert_eq!(dst, b"root");
        assert_eq!(available_output(&mut pty.master), b"root\r\n");
        // This input arrives after the username read returns, including in
        // the gap after the password prompt but before the password read.
        pty.sink.print("password: ").unwrap();
        pty.master.write_all(b"-secret\n").unwrap();
        assert_eq!(available_output(&mut pty.master), b"password: ");
        assert_eq!(
            pty.source.read_line(&mut dst, LineOptions::password()),
            Ok(13)
        );
        assert_eq!(dst, b"queued-secret");
        assert!(available_output(&mut pty.master).is_empty());
        assert_original_restored(pty);
    }

    #[test]
    fn ctrl_c_between_prompts_is_read_as_abort_without_a_signal() {
        let mut pty = pty();
        let mut dst = Vec::new();
        pty.master.write_all(b"\x03").unwrap();
        assert_secure_baseline(&pty.observer);
        assert_eq!(
            pty.source.read_line(&mut dst, LineOptions::password()),
            Err(ReadError::Aborted)
        );
        assert!(!pty.source.is_closed());
        assert!(available_output(&mut pty.master).is_empty());
        assert_original_restored(pty);
    }

    #[test]
    fn disconnected_terminal_marks_source_closed() {
        let Pty {
            master,
            observer: _,
            mut source,
            sink: _,
            ..
        } = pty();
        let mut master = Some(master);
        let mut dst = Vec::new();
        let result = source.read_line_with_activity(&mut dst, LineOptions::password(), |_| {
            master.take();
            Ok(())
        });
        assert!(result.is_err());
        assert!(source.is_closed());
        assert!(dst.is_empty());
        assert_eq!(
            source.read_line(&mut dst, LineOptions::password()),
            Err(ReadError::Eof)
        );
    }

    #[test]
    fn ordinary_files_and_pipes_are_refused() {
        let pty = pty();
        let file = tempfile::tempfile().unwrap();
        assert!(from_files(file.try_clone().unwrap(), pty.observer.try_clone().unwrap()).is_err());
        assert!(from_files(pty.observer.try_clone().unwrap(), file).is_err());
        let mut pipe = [-1; 2];
        // SAFETY: pipe points to two writable descriptors, each owned below.
        assert_eq!(unsafe { libc::pipe(pipe.as_mut_ptr()) }, 0);
        // SAFETY: pipe succeeded and returned fresh owned descriptors.
        let reader = unsafe { File::from_raw_fd(pipe[0]) };
        // SAFETY: as above, for the write end.
        let writer = unsafe { File::from_raw_fd(pipe[1]) };
        assert!(from_files(reader, pty.observer.try_clone().unwrap()).is_err());
        assert!(from_files(pty.observer.try_clone().unwrap(), writer).is_err());
    }

    #[test]
    fn read_and_echo_io_errors_restore_terminal_and_mark_closed() {
        for fail_read in [true, false] {
            let mut pty = pty();
            let before = attrs(&pty.observer);
            let mut name = [0; 1024];
            // SAFETY: name is a valid output buffer of the supplied size.
            assert_eq!(
                unsafe { libc::ttyname_r(pty.observer.as_raw_fd(), name.as_mut_ptr(), name.len()) },
                0
            );
            // SAFETY: successful ttyname_r produced a NUL-terminated name.
            let name = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
            let path = name.to_str().unwrap();
            let wrong_access = std::fs::OpenOptions::new()
                .read(!fail_read)
                .write(fail_read)
                .custom_flags(libc::O_NOCTTY)
                .open(path)
                .unwrap();
            // Keep the constructor's descriptor alive for the lifetime guard
            // while substituting the bad descriptor for the read syscall.
            let _original_input = if fail_read {
                Some(std::mem::replace(&mut pty.source.input, wrong_access))
            } else {
                pty.source.echo = wrong_access;
                None
            };
            let mut dst = Vec::new();
            let result = scripted_read(&mut pty, &mut dst, LineOptions::default(), b"a\n");
            assert_eq!(
                result,
                Err(ReadError::Io(if fail_read {
                    "cannot read console terminal"
                } else {
                    "cannot echo to console terminal"
                }))
            );
            assert!(dst.is_empty());
            assert!(pty.source.is_closed());
            assert_restored(&pty.observer, before);
            assert_original_restored(pty);
        }
    }
}
