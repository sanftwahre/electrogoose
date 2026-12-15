//! A PTY on the workspace's existing SSH connection. Only this channel belongs
//! to the terminal, so closing it leaves the SFTP channels available.
use super::session::{Input, Output};
use electro_goose::{remote::transport::RemoteSession, remote_workspace::RemotePath};
use portable_pty::PtySize;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf, client};
use std::{fmt::Write, sync::Arc, time::Duration};
use tokio::{runtime::Handle, sync::mpsc, time::timeout};

type Writer = ChannelWriteHalf<client::Msg>;
type Error = Box<dyn std::error::Error + Send + Sync>;

pub(super) fn start(
    runtime: &Handle,
    session: Arc<RemoteSession>,
    path: RemotePath,
    size: PtySize,
) -> (mpsc::Sender<Input>, async_channel::Receiver<Output>) {
    let (send, input) = mpsc::channel(256);
    let (output, receive) = async_channel::bounded(32);
    runtime.spawn(async move {
        let result = run(&session, path, size, input, &output).await;
        if let Err(error) = result {
            let _ = output.send(Err(error.to_string())).await;
        }
    });
    (send, receive)
}

async fn run(
    session: &RemoteSession,
    path: RemotePath,
    size: PtySize,
    input: mpsc::Receiver<Input>,
    output: &async_channel::Sender<Output>,
) -> Result<(), Error> {
    let (mut reader, writer) = session.open_session_channel().await?.split();
    let result = tokio::select! {
        biased;
        // Ending the session must also interrupt startup or a stalled paste.
        _ = output.closed() => Ok(()),
        result = async {
            let startup = start_shell(&mut reader, &writer, &path, size);
            timeout(Duration::from_secs(30), startup)
                .await.map_err(|_| "SSH terminal startup timed out")??;

            // Keep draining output even when the remote input window fills up.
            tokio::select! {
                result = read(&mut reader, output) => result,
                result = write(&writer, input) => result,
            }
        } => result,
    };
    drop(reader);
    let _ = writer.close().await;
    result
}

async fn start_shell(
    reader: &mut ChannelReadHalf,
    writer: &Writer,
    path: &RemotePath,
    size: PtySize,
) -> Result<(), Error> {
    writer
        .request_pty(
            true,
            "xterm-256color",
            size.cols.into(),
            size.rows.into(),
            0,
            0,
            &[],
        )
        .await?;
    accepted(reader, "Server refused a pseudo-terminal").await?;
    writer.exec(true, shell_command(path)).await?;
    accepted(reader, "Server refused an interactive shell").await
}

// SSH exec runs through the account's login shell. Pass only octal escapes
// through it, then decode in sh. The final dot preserves trailing newlines
// through command substitution, even for a non-UTF-8 directory name.
fn shell_command(path: &RemotePath) -> String {
    let mut command = String::from(r#"exec /bin/sh -c 'dir=$(printf ""#);
    for byte in path.as_bytes() {
        write!(command, "\\{byte:03o}").expect("writing to String cannot fail");
    }
    command.push_str(r#".") && cd "${dir%.}" && exec "${SHELL:-/bin/sh}" -i'"#);
    command
}

async fn accepted(reader: &mut ChannelReadHalf, rejection: &'static str) -> Result<(), Error> {
    loop {
        match reader.wait().await {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Failure | ChannelMsg::Close | ChannelMsg::Eof) | None => {
                return Err(rejection.into());
            }
            _ => {}
        }
    }
}

async fn write(writer: &Writer, mut input: mpsc::Receiver<Input>) -> Result<(), Error> {
    while let Some(event) = input.recv().await {
        match event {
            Input::Bytes(bytes) => writer.data_bytes(bytes).await?,
            Input::Resize(size) => {
                writer
                    .window_change(size.cols.into(), size.rows.into(), 0, 0)
                    .await?;
            }
        }
    }
    Ok(())
}

async fn read(
    reader: &mut ChannelReadHalf,
    output: &async_channel::Sender<Output>,
) -> Result<(), Error> {
    let mut status = None;
    loop {
        match reader.wait().await {
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                if output.send(Ok(data.to_vec())).await.is_err() {
                    return Ok(());
                }
            }
            Some(ChannelMsg::ExitStatus { exit_status }) => status = Some(exit_status),
            Some(ChannelMsg::ExitSignal { signal_name, .. }) => {
                return Err(format!("Shell terminated by {signal_name:?}").into());
            }
            Some(ChannelMsg::Close) => break,
            None => return Err("SSH connection lost".into()),
            _ => {}
        }
    }
    match status {
        Some(0) | None => Ok(()),
        Some(code) => Err(format!("Remote shell exited with status {code}").into()),
    }
}
