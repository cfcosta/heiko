use std::{collections::BTreeMap, path::Path, sync::Arc};

use heiko_luau_plugins_host::registry::Registry as PluginRegistry;
use heiko_ui_client::{
    PackageId,
    contract::Service,
    imports::ServiceImport,
    resolve::{PublicPin, PublishedService, Resolution, resolve},
};
use heiko_ui_plugin::{
    client_services::{Error, Origin, Port},
    registry::HostFuture,
};
use heiko_ui_state::client_reads::{Request as ReadRequest, Ticket};
use tokio::sync::mpsc;

use super::super::{
    Host,
    HostEventsTx,
    LocalClient,
    tests::{test_host, test_host_on},
};

pub(super) fn host_events(host: &Arc<Host>) -> HostEventsTx {
    let (tx, _) = mpsc::unbounded_channel();
    HostEventsTx {
        tx,
        host: Arc::downgrade(host),
    }
}

pub(super) fn client(host: &Arc<Host>, origin: &Origin) -> LocalClient {
    host_events(host).client(origin.clone())
}

pub(super) fn attach_port(host: Arc<Host>, service: Port) -> Arc<Host> {
    Arc::new(
        Arc::into_inner(host)
            .expect("unique test host")
            .with_service(service),
    )
}

pub(super) fn with_port(service: Port) -> (tempfile::TempDir, Arc<Host>) {
    let (directory, host) = test_host();
    (directory, attach_port(host, service))
}

pub(super) fn socket_host(service: Port) -> (tempfile::TempDir, Arc<Host>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (directory, host) = test_host_on(runtime);
    (directory, attach_port(host, service))
}

pub(super) fn plugin_registry(root: &Path) -> PluginRegistry {
    PluginRegistry::at(root.join("plugins"), root.join("allowed.json"), || {})
}

pub(super) fn resolve_single_pin(
    caller: &str,
    provider: &str,
    service_name: &str,
    alias: &str,
    schema: Service,
    queries: &[&str],
    commands: &[&str],
) -> PublicPin {
    let resolutions = resolve(
        &PackageId::new(caller),
        &[],
        &[PublishedService {
            provider: PackageId::new(provider),
            name: service_name.to_owned(),
            schema: schema.clone(),
        }],
        &BTreeMap::new(),
        [(
            alias.to_owned(),
            ServiceImport {
                service: service_name.to_owned(),
                version: schema.version,
                queries: queries.iter().map(|&q| q.to_owned()).collect(),
                commands: commands.iter().map(|&c| c.to_owned()).collect(),
                optional: false,
            },
        )],
        &BTreeMap::new(),
    )
    .unwrap();
    let Resolution::Available(service) = &resolutions[alias] else {
        panic!("expected a completed resolution for {alias}");
    };
    service.public.clone()
}

pub(super) fn unavailable<'a, T: Send + 'a>() -> HostFuture<'a, Result<T, Error>>
{
    Box::pin(async { Err(Error::Unavailable) })
}

pub(super) fn ticket(requests: &[ReadRequest]) -> Ticket {
    let [ReadRequest::Fetch(ticket)] = requests else {
        panic!("one coalesced read: {requests:?}")
    };
    ticket.clone()
}
