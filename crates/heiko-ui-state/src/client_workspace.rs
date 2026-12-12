//! Scoped reads of native workspace data for client presentation.

use std::{collections::BTreeMap, sync::LazyLock};

use heiko_crdt::canonical::{hash_value, hex_encode};
use heiko_ui_client::{
    PackageId,
    RecordId,
    Revision,
    binding::MountId,
    contract::{FieldType, Query, QueryResult},
    read::{FieldValue, Page, QueryKey, QueryScope, RawPage, RawRecord},
    run_header::{Header, QUERY, Read, SERVICE, VERSION},
};

use crate::{
    client_navigation::public_status,
    client_reads::{Changes, Notice, Reply, Ticket},
    workspace::headless::HeadlessWorkspace,
};

const PROVIDER: &str = "heiko-native";
const MAX_TITLE_BYTES: usize = 8192;

static HEADER_FIELDS: LazyLock<BTreeMap<String, FieldType>> =
    LazyLock::new(|| {
        ["project", "title", "status"]
            .into_iter()
            .map(|name| (name.to_owned(), FieldType::String))
            .collect()
    });

/// Authenticated identity held by the native consumer. It is never sent to Luau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authority {
    pub host: String,
    pub principal: String,
}

impl Authority {
    fn valid(&self) -> bool {
        [&self.host, &self.principal].into_iter().all(|value| {
            !value.is_empty()
                && value.len() <= 1024
                && value.trim() == value
                && !value.chars().any(char::is_control)
        })
    }
}

impl HeadlessWorkspace {
    fn run_header_target(&self) -> Option<(String, &heiko_agent::tool::RunId)> {
        let run = self.route().run()?;
        let project = self.active_project_id()?.0;
        (!project.is_empty()).then_some((project, run))
    }

    fn run_header_query(&self, authority: &Authority) -> Option<QueryKey> {
        let (project, id) = self.run_header_target()?;
        if !authority.valid() {
            return None;
        }
        Some(QueryKey {
            scope: QueryScope {
                host: authority.host.clone(),
                principal: authority.principal.clone(),
                provider: PackageId::new(PROVIDER),
                service: SERVICE.to_owned(),
                project,
                version: VERSION,
                query: QUERY.to_owned(),
                arguments: [(
                    "id".to_owned(),
                    FieldValue::String(id.0.to_string()),
                )]
                .into(),
            },
            cursor: None,
        })
    }

    fn project_run_header(&self) -> Option<Header> {
        let (project, id) = self.run_header_target()?;
        let run = self.synced.runs.iter().find(|run| &run.id == id)?;
        if self.project_of(run).as_str() != project
            || run.title.len() > MAX_TITLE_BYTES
        {
            return None;
        }
        let status = public_status(run);
        let id = id.0.as_ref();
        let revision =
            hash_value(&(VERSION.get(), &project, id, &run.title, status))
                .expect("run header is serializable");
        Some(Header {
            project,
            id: id.to_owned(),
            title: run.title.clone(),
            status,
            revision: Revision::new(hex_encode(&revision)),
        })
    }

    /// Captures only selected header fields under the workspace lock.
    /// The result can be passed to a view after releasing the lock.
    pub fn client_run_header(&self, fresh: bool) -> Option<Read> {
        self.run_header_target()?;
        Some(match self.project_run_header() {
            Some(header) if fresh => Read::Ready { header },
            Some(header) => Read::Stale { header },
            None => Read::Unavailable,
        })
    }
}

#[derive(PartialEq, Eq)]
struct Selection {
    key: QueryKey,
    revision: Option<Revision>,
    fresh: bool,
}

/// Keeps one mount's selected singleton on the usual subscription lifecycle.
pub struct HeaderMount {
    mount: MountId,
    selection: Option<Selection>,
}

pub struct Captured {
    ticket: Ticket,
    revision: Option<Revision>,
    fresh: bool,
    reply: Reply,
}

impl HeaderMount {
    pub fn new(mount: MountId) -> Self {
        Self {
            mount,
            selection: None,
        }
    }

    /// Call after committing navigation or replica changes. Notifications and
    /// fetch tickets are owned and can outlive the workspace lock.
    pub fn select(
        &mut self,
        workspace: &mut HeadlessWorkspace,
        authority: &Authority,
        fresh: bool,
    ) -> Changes {
        let next = workspace.run_header_query(authority).map(|key| Selection {
            key,
            revision: workspace
                .project_run_header()
                .map(|header| header.revision),
            fresh,
        });
        let previous = std::mem::replace(&mut self.selection, next);
        match (&self.selection, previous) {
            (Some(next), Some(previous)) if *next == previous => {
                Changes::default()
            }
            (Some(next), Some(previous)) if next.key == previous.key => {
                workspace.client_reads.refresh(&next.key)
            }
            (next, _) => workspace.client_reads.select(
                self.mount,
                next.as_ref().map(|selection| selection.key.clone()),
            ),
        }
    }

    /// Validates the exact native identity and produces one immutable page.
    pub fn capture(
        &self,
        workspace: &HeadlessWorkspace,
        authority: &Authority,
        ticket: &Ticket,
    ) -> Option<Captured> {
        let selection = self.selection.as_ref()?;
        if selection.key != ticket.key
            || workspace.run_header_query(authority).as_ref()
                != Some(&ticket.key)
        {
            return None;
        }
        let header = workspace.project_run_header();
        let revision = header.as_ref().map(|header| header.revision.clone());
        if revision != selection.revision {
            return None;
        }
        let reply = match header {
            Some(header) => {
                let page = Page::validate(
                    ticket.key.clone(),
                    RawPage {
                        snapshot: header.revision.clone(),
                        next: None,
                        rows: vec![RawRecord {
                            id: RecordId::new(header.id),
                            revision: header.revision,
                            fields: [
                                ("project".to_owned(), header.project.into()),
                                ("title".to_owned(), header.title.into()),
                                (
                                    "status".to_owned(),
                                    header.status.as_str().into(),
                                ),
                            ]
                            .into(),
                        }],
                    },
                    &Query {
                        returns: QueryResult::Rows,
                        limit: 1.try_into().expect("singleton"),
                    },
                    &HEADER_FIELDS,
                )
                .expect("validated native header schema");
                if selection.fresh {
                    Reply::Ready(page)
                } else {
                    Reply::Stale(page)
                }
            }
            None => Reply::Unavailable,
        };
        Some(Captured {
            ticket: ticket.clone(),
            revision,
            fresh: selection.fresh,
            reply,
        })
    }

    /// A scope switch or a newer header makes a captured response obsolete.
    pub fn deliver(
        &self,
        workspace: &mut HeadlessWorkspace,
        authority: &Authority,
        captured: Captured,
    ) -> Vec<Notice> {
        if self.selection.as_ref().is_none_or(|selection| {
            selection.key != captured.ticket.key
                || selection.revision != captured.revision
                || selection.fresh != captured.fresh
        }) || workspace.run_header_query(authority).as_ref()
            != Some(&captured.ticket.key)
            || workspace.project_run_header().map(|header| header.revision)
                != captured.revision
        {
            return Vec::new();
        }
        workspace
            .client_reads
            .deliver(&captured.ticket, captured.reply)
    }

    pub fn detach(self, workspace: &mut HeadlessWorkspace) -> Changes {
        workspace.client_reads.select(self.mount, [])
    }
}

#[cfg(test)]
mod tests {
    use heiko_agent::tool::RunId;
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_client::{
        ContributionId,
        binding::{Owner, Registry},
        read::ReadState,
        run_header::Status,
    };

    use super::*;
    use crate::{
        catalog::{Catalog, Project},
        client_reads::Request,
        route::Route,
        update::HostUpdate,
        view::{Item, RunView},
    };

    fn authority() -> Authority {
        Authority {
            host: "desk".to_owned(),
            principal: "paired-device".to_owned(),
        }
    }

    fn mount() -> HeaderMount {
        HeaderMount::new(
            Registry::<()>::default()
                .mount(Owner {
                    package: PackageId::new("layout"),
                    contribution: ContributionId::new("header"),
                    window: 1,
                    surface: "header".to_owned(),
                    project: Some("work".to_owned()),
                })
                .unwrap(),
        )
    }

    fn seeded(count: usize, messages: usize) -> HeadlessWorkspace {
        let mut workspace =
            HeadlessWorkspace::new(ReplicaId::from_bytes([7; 16]));
        workspace.apply(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: vec![
                    Project::new("work", "Work", []),
                    Project::new("other", "Other", []),
                ],
                ..Catalog::default()
            })),
            0,
        );
        workspace.select_project(&"work".into());
        for number in 0..count {
            let mut run = RunView::new(
                RunId(format!("run-{number:03}").into()),
                format!("Run {number:03}"),
                "agent",
                "provider/model",
            )
            .in_project("work", "Work");
            run.items = (0..messages)
                .map(|i| Item::Text(format!("PRIVATE_TRANSCRIPT_{number}_{i}")))
                .collect();
            workspace.apply(&HostUpdate::Run(Box::new(run)), 0);
        }
        workspace.navigate(Route::Run(RunId("run-000".into())));
        workspace
    }

    fn fetch(changes: &Changes) -> Ticket {
        let [Request::Fetch(ticket)] = changes.requests.as_slice() else {
            panic!("one selected header fetch: {:?}", changes.requests)
        };
        ticket.clone()
    }

    #[test]
    fn client_workspace_snapshot_bounds_the_header_in_host_and_persisted_replica()
     {
        let mut desktop = seeded(100, 100);
        let auth = authority();
        let mut watch = mount();
        let initial = watch.select(&mut desktop, &auth, true);
        assert_eq!(initial.notices.len(), 1);
        assert!(matches!(&*initial.notices[0].state, ReadState::Loading));
        let ticket = fetch(&initial);
        let captured = watch.capture(&desktop, &auth, &ticket).unwrap();
        let ready = watch.deliver(&mut desktop, &auth, captured);
        assert_eq!(ready.len(), 1);
        let ReadState::Ready(page) = &*ready[0].state else {
            panic!("one public page")
        };
        assert_eq!(page.rows().len(), 1);
        assert!(page.next().is_none());
        assert_eq!(page.rows()[0].reference.id.as_str(), "run-000");
        assert_eq!(page.rows()[0].fields.len(), 3);
        assert_eq!(
            page.rows()[0].fields["title"],
            FieldValue::String("Run 000".into())
        );

        let first = desktop.client_run_header(true).unwrap();
        let Read::Ready { header } = &first else {
            panic!("selected header")
        };
        let bytes = serde_json::to_vec(&first).unwrap();
        let expected = serde_json::json!({
            "state":"ready", "header": {
                "project":"work", "id":"run-000", "title":"Run 000", "status":"planning",
                "revision": page.snapshot(),
            },
        });
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            expected
        );
        assert_eq!(header.status, Status::Planning);
        assert_eq!(bytes.len(), 176);

        desktop
            .synced
            .runs
            .iter_mut()
            .find(|run| run.id.0.as_ref() == "run-000")
            .unwrap()
            .items
            .extend((0..100).map(|_| {
                Item::Text(format!("PRIVATE_TRANSCRIPT_{}", "z".repeat(4096)))
            }));
        assert_eq!(
            serde_json::to_vec(&desktop.client_run_header(true).unwrap())
                .unwrap(),
            bytes
        );
        let unchanged = watch.select(&mut desktop, &auth, true);
        assert!(unchanged.requests.is_empty() && unchanged.notices.is_empty());

        let mut phone = HeadlessWorkspace::new(ReplicaId::from_bytes([8; 16]));
        let disk = tempfile::tempdir().unwrap();
        desktop.persisted_replica().store(disk.path()).unwrap();
        let snapshot =
            crate::class_b::PersistedReplica::load(disk.path()).unwrap();
        phone.restore_replica(snapshot, 0);
        phone.select_project(&"work".into());
        phone.navigate(Route::Run(RunId("run-000".into())));
        assert_eq!(phone.client_run_header(true), Some(first.clone()));
        assert_eq!(
            phone.client_run_header(false),
            Some(Read::Stale {
                header: header.clone()
            })
        );
        let mut cached = mount();
        let offline = fetch(&cached.select(&mut phone, &auth, false));
        let captured = cached.capture(&phone, &auth, &offline).unwrap();
        let noticed = cached.deliver(&mut phone, &auth, captured);
        assert_eq!(noticed.len(), 1);
        assert!(
            matches!(&*noticed[0].state, ReadState::Stale(mirror) if mirror == page)
        );
        assert_eq!(watch.detach(&mut desktop).notices.len(), 0);
    }

    #[test]
    fn client_workspace_snapshot_rejects_obsolete_selection_and_unrelated_updates()
     {
        let mut workspace = seeded(3, 1);
        let auth = authority();
        let mut watch = mount();
        let first = fetch(&watch.select(&mut workspace, &auth, true));
        let pending = watch.capture(&workspace, &auth, &first).unwrap();
        let foreign = Authority {
            principal: "other-device".to_owned(),
            ..auth.clone()
        };
        assert!(watch.capture(&workspace, &foreign, &first).is_none());

        workspace.apply(
            &HostUpdate::Titled {
                run: RunId("run-001".into()),
                title: "Changed other".into(),
            },
            0,
        );
        assert!(watch.select(&mut workspace, &auth, true).notices.is_empty());
        assert_eq!(watch.deliver(&mut workspace, &auth, pending).len(), 1);

        workspace.apply(
            &HostUpdate::Titled {
                run: RunId("run-000".into()),
                title: "Changed selected".into(),
            },
            0,
        );
        let next = watch.select(&mut workspace, &auth, true);
        assert!(matches!(&*next.notices[0].state, ReadState::Stale(_)));
        let next = fetch(&next);
        let pendant = watch.capture(&workspace, &auth, &next).unwrap();
        workspace.select_project(&"other".into());
        assert!(watch.deliver(&mut workspace, &auth, pendant).is_empty());
        assert!(watch.capture(&workspace, &auth, &next).is_none());

        workspace.select_project(&"work".into());
        workspace.navigate(Route::Run(RunId("run-000".into())));
        let late = watch.capture(&workspace, &auth, &next).unwrap();
        workspace
            .synced
            .runs
            .retain(|run| run.id.0.as_ref() != "run-000");
        assert!(watch.deliver(&mut workspace, &auth, late).is_empty());
        assert_eq!(workspace.client_run_header(true), Some(Read::Unavailable));
        let deleted = watch.select(&mut workspace, &auth, true);
        let [Request::Cancel(_), Request::Fetch(ticket)] =
            deleted.requests.as_slice()
        else {
            panic!(
                "deletion cancels the original ticket: {:?}",
                deleted.requests
            );
        };
        let removed = watch.capture(&workspace, &auth, ticket).unwrap();
        let final_notice = watch.deliver(&mut workspace, &auth, removed);
        assert!(matches!(&*final_notice[0].state, ReadState::Unavailable));
    }
}
