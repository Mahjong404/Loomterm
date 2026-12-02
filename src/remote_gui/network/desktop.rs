use std::{
    io,
    sync::{
        Arc,
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, bail, ensure};
use loomterm_daemon::{
    Client,
    protocol::{DESKTOP_BUSY, DESKTOP_REPLY_MAX, DESKTOP_REPLY_PART, Reply, Request},
};

use super::{Connection, Publisher, Update};

pub(super) enum Job {
    Commit,
    Reply(String),
}

type ReplyJob = (String, u64, Job);

pub(super) fn start(
    client: Arc<Client>,
    lease: String,
    connection: Connection,
    mut updates: Publisher,
) -> io::Result<(SyncSender<ReplyJob>, JoinHandle<()>)> {
    let (sender, receiver) = mpsc::sync_channel::<ReplyJob>(2);
    let worker = thread::Builder::new()
        .name("loomterm-remote-desktop".into())
        .spawn(move || {
            for (terminal, ticket, job) in receiver {
                if connection.is_closed() {
                    break;
                }
                let result = match job {
                    Job::Commit => commit(&client, &lease, &terminal, ticket).map(|until| {
                        updates.publish(Update::DesktopCommit {
                            terminal,
                            ticket,
                            until,
                        });
                    }),
                    Job::Reply(bytes) => {
                        send(&client, &connection, &lease, &terminal, ticket, &bytes).map(|()| {
                            updates.publish(Update::DesktopCompleted { terminal, ticket });
                        })
                    }
                };
                if let Err(error) = result {
                    log::debug!("desktop reply {ticket} not delivered: {error}");
                }
            }
        })?;
    Ok((sender, worker))
}

pub(super) fn receive(
    client: &Client,
    lease: &str,
    terminal: &str,
    updates: &mut Publisher,
) -> anyhow::Result<bool> {
    for _ in 0..4 {
        if !updates.desktop_ready() {
            return Ok(true);
        }
        match super::request(
            client,
            Request::DesktopEvent {
                lease: lease.into(),
                terminal: terminal.into(),
            },
        )? {
            Reply::Desktop { event: Some(event) } => updates.publish(Update::Desktop(event)),
            Reply::Desktop { event: None } => return Ok(false),
            _ => bail!("unexpected Daemon desktop response"),
        }
    }
    Ok(true)
}

fn commit(client: &Client, lease: &str, terminal: &str, ticket: u64) -> anyhow::Result<Instant> {
    let start = Instant::now();
    let response = client.request(Request::DesktopCommit {
        lease: lease.into(),
        terminal: terminal.into(),
        ticket,
    })?;
    ensure!(
        terminal
            .split_once(':')
            .is_some_and(|(instance, _)| response.instance.id == instance),
        "Loomterm Daemon restarted"
    );
    match response.reply {
        Reply::DesktopCommit { millis } if (1..=250).contains(&millis) => {
            Ok(start + Duration::from_millis(u64::from(millis)))
        }
        Reply::Error { message, .. } => bail!("{message}"),
        _ => bail!("unexpected Daemon desktop commit"),
    }
}

fn send(
    client: &Client,
    connection: &Connection,
    lease: &str,
    terminal: &str,
    ticket: u64,
    bytes: &str,
) -> anyhow::Result<()> {
    ensure!(
        bytes.len() <= DESKTOP_REPLY_MAX,
        "desktop response exceeds budget"
    );
    let instance = terminal.split_once(':').context("invalid Terminal ID")?.0;
    let end = Instant::now() + Duration::from_secs(12);
    let mut offset = 0;
    while offset < bytes.len() {
        ensure!(
            !connection.is_closed() && Instant::now() < end,
            "desktop reply cancelled"
        );
        let mut limit = (offset + DESKTOP_REPLY_PART).min(bytes.len());
        while !bytes.is_char_boundary(limit) {
            limit -= 1;
        }
        let to = offset
            + bytes[offset..limit]
                .rfind("\x1b\\")
                .context("desktop reply exceeds the frame limit")?
            + 2;
        let reply = client.request(Request::DesktopReply {
            lease: lease.into(),
            terminal: terminal.into(),
            ticket,
            bytes: bytes[offset..to].into(),
            finished: to == bytes.len(),
        })?;
        ensure!(reply.instance.id == instance, "Loomterm Daemon restarted");
        match reply.reply {
            Reply::Ok => offset = to,
            Reply::Error {
                code: DESKTOP_BUSY, ..
            } => thread::sleep(Duration::from_millis(20)),
            Reply::Error { message, .. } => bail!("{message}"),
            _ => bail!("unexpected Daemon desktop reply"),
        }
    }
    Ok(())
}
