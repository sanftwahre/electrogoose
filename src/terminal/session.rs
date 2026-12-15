use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    sync::mpsc::{self, SyncSender},
    thread,
    time::Duration,
};

pub(super) enum Input {
    Bytes(String),
    Resize(PtySize),
}

pub(super) type Output = Result<Vec<u8>, String>;

pub(super) fn start(
    path: PathBuf,
    size: PtySize,
) -> io::Result<(SyncSender<Input>, async_channel::Receiver<Output>)> {
    let (send, input) = mpsc::sync_channel(256);
    let (output, receive) = async_channel::bounded(32);
    thread::Builder::new()
        .name("terminal".into())
        .spawn(move || {
            if let Err(error) = run(path, size, input, &output) {
                let _ = output.send_blocking(Err(error.to_string()));
            }
        })?;
    Ok((send, receive))
}

fn run(
    path: PathBuf,
    size: PtySize,
    input: mpsc::Receiver<Input>,
    output: &async_channel::Sender<Output>,
) -> io::Result<()> {
    // portable-pty otherwise silently substitutes the home directory.
    if !path.metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let pair = native_pty_system()
        .openpty(size)
        .map_err(io::Error::other)?;
    let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
    let mut writer = pair.master.take_writer().map_err(io::Error::other)?;
    let mut command = CommandBuilder::new_default_prog();
    command.cwd(&path);
    command.env("PWD", &path);
    command.env("TERM", "xterm-256color");
    let mut child = pair
        .slave
        .spawn_command(command)
        .map_err(io::Error::other)?;
    drop(pair.slave);
    let stream = output.clone();
    let result = (|| {
        thread::Builder::new()
            .name("terminal reader".into())
            .spawn(move || {
                let mut buffer = [0; 8192];
                loop {
                    let chunk = match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(n) => Ok(buffer[..n].to_vec()),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => Err(e.to_string()),
                    };
                    let failed = chunk.is_err();
                    if stream.send_blocking(chunk).is_err() || failed {
                        break;
                    }
                }
            })?;
        loop {
            match input.recv_timeout(Duration::from_millis(100)) {
                Ok(Input::Bytes(bytes)) => writer.write_all(bytes.as_bytes())?,
                Ok(Input::Resize(size)) => pair.master.resize(size).map_err(io::Error::other)?,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if child.try_wait()?.is_some() {
                return Ok(());
            }
        }
        Ok(())
    })();
    if child.try_wait()?.is_none() {
        let _ = child.kill();
        child.wait()?;
    }
    result
}
