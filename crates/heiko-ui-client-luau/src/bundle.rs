//! Stages verified client archives using locally approved inputs.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{
    PackageId,
    activation::Target,
    binding::{MountId, Owner, Registry},
    bundle::{Pin, Verified, module_name},
    read::ReadState,
    resolve::PublicPin,
};
use serde_json::Value;

use crate::{
    Cancellation,
    Failure,
    FailureKind,
    Phase,
    Program,
    component::{
        Checkpoint,
        Component,
        Installation,
        actions::{ActionError, ActionMount},
    },
    composer,
    contributions::Collection,
    imports::import_sites,
    list_page,
    root,
    status,
};

/// The selected digest and grants from the local activation policy.
pub struct Approval<'a> {
    pub package: &'a PackageId,
    pub digest: &'a str,
    pub pins: &'a BTreeMap<String, PublicPin>,
}

/// The local mount supplies the authenticated query scope and its current rows.
pub struct PageInput<'a> {
    pub mount: MountId,
    pub owner: &'a Owner,
    pub host: &'a str,
    pub principal: &'a str,
    pub project: &'a str,
    pub read: &'a ReadState,
    pub layout: list_page::Layout,
}

pub fn load_contributions(
    verified: &Verified,
    approval: &Approval<'_>,
    cancel: &Cancellation,
) -> Result<Collection, Failure> {
    let (program, module) = program(verified, approval)?;
    Collection::load(program, module, approval.pins.clone(), cancel)
}

pub fn stage_root(
    verified: &Verified,
    approval: &Approval<'_>,
    view: &Value,
) -> Result<(root::Root, root::Frame), Failure> {
    stage_root_with_children(verified, approval, view, &BTreeMap::new())
}

pub fn stage_root_with_children(
    verified: &Verified,
    approval: &Approval<'_>,
    view: &Value,
    children: &BTreeMap<String, MountId>,
) -> Result<(root::Root, root::Frame), Failure> {
    let collection =
        load_contributions(verified, approval, &Cancellation::default())?;
    let root = root::Root::from_collection(collection, None)?;
    let frame = root.render_with_children(view, children)?;
    Ok((root, frame))
}

pub fn stage_list_page(
    verified: &Verified,
    approval: &Approval<'_>,
    input: PageInput<'_>,
) -> Result<(list_page::ListPage, list_page::Frame), Failure> {
    let collection =
        load_contributions(verified, approval, &Cancellation::default())?;
    let page = list_page::ListPage::from_collection(
        collection,
        Some(input.owner.contribution.as_str()),
    )?;
    if input.owner.package != page.page().contribution.package
        || input.owner.contribution != page.page().contribution.contribution
        || input.owner.project.as_deref() != Some(input.project)
        || input.host.is_empty()
        || input.principal.is_empty()
        || input.project.is_empty()
    {
        return Err(failure(
            verified,
            &verified.metadata().entry,
            "list page mount belongs to a different scope",
        ));
    }

    let key = page.query(
        input.host.to_owned(),
        input.principal.to_owned(),
        input.project.to_owned(),
    );
    let frame = page.render(
        input.mount,
        &key,
        input.read,
        input.layout,
        Cancellation::default(),
    )?;
    Ok((page, frame))
}

pub fn stage_component(
    verified: &Verified,
    approval: &Approval<'_>,
    props: Value,
    inputs: &Value,
    installation: Installation,
    previous: Option<&Checkpoint>,
    cancel: &Cancellation,
) -> Result<Component, Failure> {
    let (program, module) = program(verified, approval)?;
    Component::install(
        program,
        module,
        props,
        inputs,
        installation,
        previous,
        cancel,
    )
}

pub struct ActionInput<'a> {
    pub owner: Owner,
    pub props: Value,
    pub inputs: &'a Value,
    pub checkpoint: Option<(Installation, Option<&'a Checkpoint>)>,
}

pub fn stage_action_component(
    verified: &Verified,
    approval: &Approval<'_>,
    input: ActionInput<'_>,
    registry: &mut Registry<Target>,
    cancel: &Cancellation,
) -> Result<ActionMount, ActionError> {
    let (program, module) =
        program(verified, approval).map_err(ActionError::Component)?;
    let (installation, saved) = match input.checkpoint {
        Some((installation, saved)) => (Some(installation), saved),
        None => (None, None),
    };
    let component = Component::install_scoped(
        program,
        module,
        input.props,
        input.inputs,
        approval.pins.clone(),
        installation,
        saved,
        cancel,
    )
    .map_err(ActionError::Component)?;
    ActionMount::bind(component, input.owner, registry)
}

pub fn stage_composer<'a>(
    verified: &Verified,
    approval: &Approval<'_>,
    props: composer::Props,
    base: &'a composer::Base,
    ancestry: &[Owner],
    cancel: &Cancellation,
) -> Result<(composer::Wrapper, composer::Frame<'a>), Failure> {
    let collection = load_contributions(verified, approval, cancel)?;
    let wrapper = composer::Wrapper::from_collection(collection, None)?;
    let frame = wrapper.compose(props, base, ancestry, cancel)?;
    Ok((wrapper, frame))
}

pub fn stage_status(
    verified: &Verified,
    approval: &Approval<'_>,
    props: &status::RunStatus,
    cancel: &Cancellation,
) -> Result<(status::StatusSet, Vec<Option<status::StatusLine>>), Failure> {
    let collection = load_contributions(verified, approval, cancel)?;
    let set = status::StatusSet::from_collection(collection);
    let lines = set
        .render(props, cancel)
        .into_iter()
        .map(|(_, result)| result)
        .collect::<Result<_, _>>()?;
    Ok((set, lines))
}

fn program(
    verified: &Verified,
    approval: &Approval<'_>,
) -> Result<(Program, String), Failure> {
    let metadata = verified.metadata();
    if metadata.package != *approval.package
        || verified.digest() != approval.digest
    {
        return Err(failure(
            verified,
            &metadata.entry,
            "client bundle does not match its activation approval",
        ));
    }
    let available =
        verified.pins().iter().filter_map(|(alias, pin)| match pin {
            Pin::Available(pin) => Some((alias, pin.as_ref())),
            Pin::OptionalUnavailable(_) => None,
        });
    if !available.eq(approval.pins.iter()) {
        return Err(failure(
            verified,
            &metadata.entry,
            "client bundle pins do not match its activation grants",
        ));
    }
    let entry = module_name(&metadata.entry).expect("verified entry path");
    let mut modules = BTreeMap::new();
    visit(verified, entry, &mut BTreeSet::new(), &mut modules)?;
    for (file, _) in verified.files() {
        if let Some(name) = module_name(file)
            && !modules.contains_key(name)
        {
            return Err(failure(
                verified,
                file,
                "module is outside the client entry's import graph",
            ));
        }
    }
    Ok((
        Program::v1(metadata.package.clone(), modules),
        entry.to_owned(),
    ))
}

fn visit(
    verified: &Verified,
    name: &str,
    active: &mut BTreeSet<String>,
    modules: &mut BTreeMap<String, String>,
) -> Result<(), Failure> {
    let path = format!("src/{name}.luau");
    let error = |message| failure(verified, &path, message);
    if modules.contains_key(name) {
        return Ok(());
    }
    if !crate::client_module_name(name) {
        return Err(error("module name is reserved outside the client role"));
    }
    if active.len() >= 128 {
        return Err(error("import chain exceeds 128 entries"));
    }
    if !active.insert(name.to_owned()) {
        return Err(error("client import cycle"));
    }
    let source = verified.file(&path).ok_or_else(|| {
        error("module is absent from the verified client bundle")
    })?;
    let source = std::str::from_utf8(source).expect("verified client source");
    let imports = import_sites(source)
        .map_err(|message| failure(verified, &path, message))?;
    for import in imports {
        if import.name != "heiko" {
            visit(verified, &import.name, active, modules).map_err(
                |mut error| {
                    error.message = format!(
                        "{path} imports {:?}: {}",
                        import.name, error.message
                    );
                    error
                },
            )?;
        }
    }
    active.remove(name);
    modules.insert(name.to_owned(), source.to_owned());
    Ok(())
}

fn failure(
    verified: &Verified,
    source: &str,
    message: impl Into<String>,
) -> Failure {
    Failure {
        package: verified.metadata().package.clone(),
        source: source.to_owned(),
        phase: Phase::Load,
        kind: FailureKind::Runtime,
        message: message.into(),
    }
}
