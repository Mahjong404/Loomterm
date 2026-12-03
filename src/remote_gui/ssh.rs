use std::{path::Path, sync::Arc, time::Duration};

use futures::channel::oneshot;
use gpui::{Context, Task};

use crate::files::Remote;

use super::{Command, Connection, RemoteWorkspace};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Source {
    pub terminal: String,
    pub host: String,
    pub cwd: String,
}

#[derive(Default)]
pub(super) struct Follow {
    pub source: Option<Source>,
    pub task: Option<Task<()>>,
}

pub(super) fn follow(
    connection: Connection,
    source: Source,
    cx: &mut Context<RemoteWorkspace>,
) -> Task<()> {
    cx.spawn(async move |workspace, cx| {
        loop {
            let (reply, route) = oneshot::channel();
            if connection
                .send(
                    Some(source.terminal.clone()),
                    Command::SshFilesRoute {
                        host: source.host.clone(),
                        cwd: source.cwd.clone(),
                        reply,
                    },
                )
                .is_ok()
            {
                let route = route.await.ok().flatten();
                if workspace
                    .update(cx, |workspace, cx| {
                        if workspace.ssh_files.source.as_ref() != Some(&source) {
                            return false;
                        }
                        workspace.files.update(cx, |files, cx| {
                            if let Some(route) = route {
                                if !files
                                    .remote()
                                    .is_some_and(|current| current.reaches(&source.host, &route))
                                {
                                    match Remote::open(source.host.clone(), route) {
                                        Ok(remote) => files.show(
                                            Path::new(&source.cwd),
                                            Some(Arc::new(remote)),
                                            cx,
                                        ),
                                        Err(error) => log::debug!("SSH Files: {error:#}"),
                                    }
                                }
                            } else if files.remote().is_some() {
                                files.show(&workspace.folder, None, cx);
                            }
                        });
                        true
                    })
                    .ok()
                    != Some(true)
                {
                    break;
                }
            }
            cx.background_executor().timer(Duration::from_secs(2)).await;
        }
    })
}
