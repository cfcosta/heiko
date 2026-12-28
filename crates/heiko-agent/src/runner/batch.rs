//! A batch of tool calls: each call through the plugins' `before_tool`,
//! started, its nested calls, and its result through
//! `after_tool_result`.

mod calls;

use calls::{CallMode, Calls};

use super::{
    toolbox::{Ready, schedule},
    *,
};

pub(super) enum Prepared {
    /// Answered without running the tool.
    Immediate(ToolOutput),
    Ready {
        tool: LoopTool,
        call: ToolCall,
    },
}

/// Where a call's result goes once its tool returns.
pub(super) enum Origin {
    /// Into the batch's results, at this index.
    Batch(usize),
    /// Back to the tool that made the call.
    Nested {
        /// The scope of the call that made it.
        scope: u64,
        parent: Arc<str>,
        reply: oneshot::Sender<Result<ToolOutput, ToolError>>,
    },
}

impl Origin {
    pub(super) fn parent(&self) -> Option<&str> {
        match self {
            Self::Batch(_) => None,
            Self::Nested { parent, .. } => Some(parent),
        }
    }
}

/// A call whose tool has returned.
pub(super) struct Finished {
    origin: Origin,
    call: ToolCall,
    /// The scope of the nested calls this call made.
    scope: u64,
    result: Result<ToolOutput, ToolError>,
}

/// A running call's nested calls.
pub(super) struct Scope {
    /// The running call's id.
    id: Arc<str>,
    /// Closed when the call's tool returns.
    open: Arc<AtomicBool>,
    /// The token of the nested calls, cancelled when the call ends.
    children: CancellationToken,
    /// How many nested calls it made: the last one's number.
    made: u32,
    calls: Calls<Queued>,
}

/// A prepared nested call that has not started.
pub(super) struct Queued {
    tool: LoopTool,
    call: ToolCall,
    reply: oneshot::Sender<Result<ToolOutput, ToolError>>,
}

/// One batch's running calls, the model's and the nested ones.
pub(super) struct Batch {
    pending: FuturesUnordered<ToolFuture>,
    scopes: HashMap<u64, Scope>,
    next_scope: u64,
    updates: mpsc::UnboundedSender<(Arc<str>, ToolOutput)>,
    requests: mpsc::UnboundedSender<NestedRequest>,
    /// Each nested call's parent, for its updates' events.
    parents: HashMap<Arc<str>, Arc<str>>,
    /// For each file a call changes, the active calls changing or waiting
    /// to change it, in submission order (`AgentTool::mutates`).
    mutations: HashMap<std::path::PathBuf, Vec<Mutation>>,
    /// Active mutation-queue edges: `waiter -> holders` it waits for.
    mutation_waits: HashMap<Arc<str>, Vec<Arc<str>>>,
    /// Active parent-to-child edges: `parent -> active nested children`.
    active_children: HashMap<Arc<str>, Vec<Arc<str>>>,
}

/// An active call that mutates a file.
struct Mutation {
    id: Arc<str>,
    ended: Ended,
}

/// When a call ends, however it ends: its sender is dropped with its
/// task.
type Ended = futures_util::future::Shared<oneshot::Receiver<()>>;

impl Batch {
    /// Drops a scope that has ended and has no calls left.
    pub(super) fn forget(&mut self, key: u64) {
        if self
            .scopes
            .get(&key)
            .is_some_and(|scope| scope.calls.is_done())
        {
            self.scopes.remove(&key);
        }
    }

    /// Removes wait-for bookkeeping once call `id` has finished.
    fn release_waits(&mut self, id: &str) {
        self.mutation_waits.remove(id);
        self.active_children.remove(id);
        if let Some(parent) = self.parents.get(id).cloned()
            && let Some(children) = self.active_children.get_mut(&parent)
        {
            children.retain(|child| child.as_ref() != id);
            if children.is_empty() {
                self.active_children.remove(&parent);
            }
        }
    }

    /// Ancestors of `id`, nearest parent first.
    fn ancestors(&self, id: &str) -> Vec<Arc<str>> {
        let mut out = Vec::new();
        let mut cur = id;
        while let Some(parent) = self.parents.get(cur) {
            out.push(parent.clone());
            cur = parent;
        }
        out
    }

    /// Whether `candidate` is nested strictly under `ancestor`.
    fn is_descendant(&self, candidate: &str, ancestor: &str) -> bool {
        let mut cur = candidate;
        while let Some(parent) = self.parents.get(cur) {
            if parent.as_ref() == ancestor {
                return true;
            }
            cur = parent;
        }
        false
    }

    /// Whether any call in `starts` transitively waits on `id` or an
    /// ancestor of `id` via active mutation queues or nested children.
    fn would_cycle(
        &self,
        id: &str,
        ancestors: &[Arc<str>],
        starts: &[Arc<str>],
    ) -> bool {
        let is_target = |node: &str| {
            node == id || ancestors.iter().any(|anc| anc.as_ref() == node)
        };
        let mut seen: std::collections::HashSet<&str> =
            std::collections::HashSet::new();
        let mut stack: Vec<&str> = starts.iter().map(Arc::as_ref).collect();
        while let Some(node) = stack.pop() {
            if is_target(node) {
                return true;
            }
            if !seen.insert(node) {
                continue;
            }
            if let Some(waits) = self.mutation_waits.get(node) {
                stack.extend(waits.iter().map(Arc::as_ref));
            }
            if let Some(children) = self.active_children.get(node) {
                stack.extend(children.iter().map(Arc::as_ref));
            }
        }
        false
    }

    /// Registers a mutating call on `path`, returning the predecessors it
    /// must wait for and the guard sender dropped when this call ends.
    ///
    /// If an ancestor already holds `path`, this call executes inside that
    /// ancestor's turn: it waits only for earlier sibling descendants of
    /// that nearest mutating ancestor, never for the ancestor itself or
    /// external calls queued behind the ancestor. Returns `Err` if waiting
    /// would form a cross-file cycle (e.g., A holds f1 and nests f2 while
    /// B holds f2 and nests f1).
    fn register_mutation(
        &mut self,
        path: std::path::PathBuf,
        id: Arc<str>,
    ) -> Result<(Vec<Ended>, oneshot::Sender<()>), String> {
        let ancestors = self.ancestors(&id);
        let owner = {
            let entries = self.mutations.entry(path.clone()).or_default();
            entries.retain(|entry| entry.ended.peek().is_none());
            ancestors
                .iter()
                .find(|anc| entries.iter().any(|entry| &entry.id == *anc))
                .cloned()
        };
        let entries = self.mutations.get(&path).expect("inserted above");
        let predecessors: Vec<(Arc<str>, Ended)> = match owner {
            Some(ref owner) => entries
                .iter()
                .filter(|entry| {
                    !ancestors.contains(&entry.id)
                        && self.is_descendant(&entry.id, owner)
                })
                .map(|entry| (entry.id.clone(), entry.ended.clone()))
                .collect(),
            None => entries
                .iter()
                .map(|entry| (entry.id.clone(), entry.ended.clone()))
                .collect(),
        };
        let wait_ids: Vec<Arc<str>> =
            predecessors.iter().map(|(pid, _)| pid.clone()).collect();
        if !wait_ids.is_empty() && self.would_cycle(&id, &ancestors, &wait_ids)
        {
            return Err(format!(
                "cannot mutate {}: another active call is already waiting on \
                 this call's path",
                path.display()
            ));
        }
        if !wait_ids.is_empty() {
            self.mutation_waits.insert(id.clone(), wait_ids);
        }
        let before: Vec<Ended> =
            predecessors.into_iter().map(|(_, ended)| ended).collect();
        let (ended, end) = oneshot::channel();
        self.mutations
            .get_mut(&path)
            .expect("inserted above")
            .push(Mutation {
                id,
                ended: futures_util::FutureExt::shared(end),
            });
        Ok((before, ended))
    }
}

/// The id of the `n`th nested call made by the call `parent`.
pub(crate) fn nested_id(parent: &str, n: u32) -> String {
    format!("{parent}/{n}")
}

/// A running tool call.
pub(super) type ToolFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Finished> + Send>>;

impl Runner {
    /// Fails every call of a response cut off by the output limit.
    async fn fail_truncated(
        &mut self,
        tools: PendingTools,
    ) -> Result<ClosedTurn, StoreError> {
        let mut results = Vec::with_capacity(tools.count());
        for call in tools.answer().tool_calls() {
            let args = Value::Object(call.arguments.clone());
            self.sink
                .emit_tool_start(&call.id, &call.name, args, None)
                .await;
            let output = ToolOutput::text(format!(
                "Tool call \"{}\" {TRUNCATED}",
                call.name
            ));
            self.sink
                .emit_tool_end(&call.id, output.clone(), true, None)
                .await;
            results.push(self.outcome(output, true));
        }
        Ok(tools.close(results)?)
    }

    /// Consume the batch and close its answer in source order. Nested
    /// tool results go back to their parent and never enter the exchange.
    pub(super) async fn execute(
        &mut self,
        tools: PendingTools,
        transcript: &[Message],
    ) -> Result<
        (ClosedTurn, Vec<crate::symbolic_io::ExternalizedHandle>),
        StoreError,
    > {
        if tools.answer().stop_reason == MessageStop::Length {
            return Ok((self.fail_truncated(tools).await?, Vec::new()));
        }
        if let Some(mirror) = &self.context_mirror {
            mirror.begin_batch(tools.count());
        }
        let message = tools.answer();
        let mut outcomes: Vec<Option<(ToolOutput, bool)>> =
            vec![None; tools.count()];
        let mut ready: Vec<Ready> = Vec::new();
        for (index, call) in message.tool_calls().enumerate() {
            let args = Value::Object(call.arguments.clone());
            self.sink
                .emit_tool_start(&call.id, &call.name, args.clone(), None)
                .await;
            if let Some(error) = &call.arguments_error {
                let output = ToolOutput::text(error.clone());
                self.sink
                    .emit_tool_end(&call.id, output.clone(), true, None)
                    .await;
                outcomes[index] = Some((output, true));
                continue;
            }
            let tool = self.tools.for_model(&call.name);
            match self.prepare(tool, &call.id, &call.name, args, None).await {
                Prepared::Immediate(output) => {
                    self.sink
                        .emit_tool_end(&call.id, output.clone(), true, None)
                        .await;
                    outcomes[index] = Some((output, true));
                }
                Prepared::Ready { tool, call } => {
                    ready.push((index, tool, call))
                }
            }
        }

        let mut groups = schedule(ready);
        let (updates_tx, mut updates_rx) = mpsc::unbounded_channel();
        let (requests_tx, mut requests_rx) = mpsc::unbounded_channel();
        let mut batch = Batch {
            pending: FuturesUnordered::new(),
            scopes: HashMap::new(),
            next_scope: 0,
            updates: updates_tx,
            requests: requests_tx,
            parents: HashMap::new(),
            mutations: HashMap::new(),
            mutation_waits: HashMap::new(),
            active_children: HashMap::new(),
        };
        let mut skipped = Vec::new();
        self.launch(&mut groups, &mut batch, &mut skipped);
        while !batch.pending.is_empty() {
            tokio::select! {
                Some((call_id, partial)) = updates_rx.recv() => {
                    let parent = batch.parents.get(&call_id).map(AsRef::as_ref);
                    self.sink.emit_tool_update(&call_id, partial, parent).await;
                }
                Some(request) = requests_rx.recv() => {
                    self.nested(&mut batch, request).await;
                }
                Some(finished) = batch.pending.next() => {
                    // Updates sent before the tool resolved come first.
                    while let Ok((call_id, partial)) = updates_rx.try_recv() {
                        let parent = batch.parents.get(&call_id).map(AsRef::as_ref);
                        self.sink.emit_tool_update(&call_id, partial, parent).await;
                    }
                    if let Some((index, output, is_error)) = self
                        .finished(&mut batch, finished, transcript, message)
                        .await
                    {
                        outcomes[index] = Some((output, is_error));
                    }
                    // A group done, the next one starts.
                    self.launch(&mut groups, &mut batch, &mut skipped);
                }
            }
        }
        for (index, call) in skipped {
            let output = ToolOutput::text(CANCELLED);
            self.sink
                .emit_tool_end(&call.id, output.clone(), true, None)
                .await;
            outcomes[index] = Some((output, true));
        }

        let mut results = Vec::with_capacity(tools.count());
        let mut symbolic_handles = Vec::new();
        for (call, outcome) in message.tool_calls().zip(outcomes) {
            let (output, is_error) = outcome.ok_or_else(|| {
                heiko_store::ExchangeError::Missing(call.id.clone())
            })?;
            let output = if let Some(config) = &self.symbolic_io {
                let (output, handles) =
                    crate::symbolic_io::externalize_tool_output(
                        config,
                        &call.name,
                        output,
                        &self.sink.cancel,
                    )
                    .await;
                symbolic_handles.extend(handles);
                output
            } else {
                output
            };
            results.push(self.outcome(output, is_error));
        }
        Ok((tools.close(results)?, symbolic_handles))
    }

    /// Takes a nested call from a running tool: numbers it, prepares it
    /// as a model's call is prepared, and starts it when its scope lets
    /// it. A call whose caller has ended fails at once, without events.
    pub(super) async fn nested(
        &mut self,
        batch: &mut Batch,
        request: NestedRequest,
    ) {
        let NestedRequest {
            scope: key,
            name,
            args,
            reply,
        } = request;
        let Some(scope) = batch
            .scopes
            .get_mut(&key)
            .filter(|scope| scope.open.load(Ordering::SeqCst))
        else {
            let _ = reply.send(Err(ENDED.into()));
            return;
        };
        scope.made += 1;
        let parent = scope.id.clone();
        let id = nested_id(&parent, scope.made);
        batch.parents.insert(id.as_str().into(), parent.clone());
        self.sink
            .emit_tool_start(&id, &name, args.clone(), Some(&parent))
            .await;
        let tool = self.tools.for_tool(&name);
        match self.prepare(tool, &id, &name, args, Some(&parent)).await {
            Prepared::Immediate(output) => {
                self.sink
                    .emit_tool_end(&id, output.clone(), true, Some(&parent))
                    .await;
                let _ = reply.send(Err(ToolError::output(output)));
            }
            Prepared::Ready { tool, call } => {
                let mode = match tool.tool.execution_mode() {
                    ExecutionMode::Parallel => CallMode::Parallel,
                    ExecutionMode::Grouped => {
                        CallMode::Grouped(tool.tool.name().to_owned())
                    }
                    ExecutionMode::Sequential => CallMode::Sequential,
                };
                let queued = Queued { tool, call, reply };
                let refused = match batch.scopes.get_mut(&key) {
                    Some(scope) => scope.calls.queue(queued, mode),
                    None => Some(queued),
                };
                // Its caller ended while it was prepared.
                if let Some(Queued { call, reply, .. }) = refused {
                    let output = ToolOutput::text(CANCELLED);
                    self.sink
                        .emit_tool_end(
                            &call.id,
                            output.clone(),
                            true,
                            Some(&parent),
                        )
                        .await;
                    let _ = reply.send(Err(ToolError::output(output)));
                    return;
                }
                self.start_waiting(batch, key);
            }
        }
    }

    /// Starts the scope's waiting calls in order, while its calls are
    /// running: a sequential tool's call starts alone and runs alone.
    pub(super) fn start_waiting(&self, batch: &mut Batch, key: u64) {
        let Some(scope) = batch.scopes.get_mut(&key) else {
            return;
        };
        if !scope.open.load(Ordering::SeqCst) {
            // The caller has returned; its end cancels these.
            return;
        }
        let starting = scope.calls.start();
        let (cancel, parent) = (scope.children.clone(), scope.id.clone());
        for Queued { tool, call, reply } in starting {
            let origin = Origin::Nested {
                scope: key,
                parent: parent.clone(),
                reply,
            };
            self.start_call(batch, tool, call, cancel.clone(), origin);
        }
    }

    /// Ends a call's scope: cancels the nested calls it left running,
    /// and fails the ones still waiting.
    pub(super) async fn end_scope(&mut self, batch: &mut Batch, key: u64) {
        let Some(scope) = batch.scopes.get_mut(&key) else {
            return;
        };
        scope.open.store(false, Ordering::SeqCst);
        scope.children.cancel();
        let parent = scope.id.clone();
        let waiting = scope.calls.end();
        for queued in waiting {
            let output = ToolOutput::text(CANCELLED);
            self.sink
                .emit_tool_end(
                    &queued.call.id,
                    output.clone(),
                    true,
                    Some(&parent),
                )
                .await;
            let _ = queued.reply.send(Err(ToolError::output(output)));
        }
        batch.forget(key);
    }

    /// Handles a call whose tool returned: ends its scope, runs the
    /// plugins' `after_tool_result`, emits `ToolEnd`, and hands the
    /// result on. Returns a batch call's index and result.
    pub(super) async fn finished(
        &mut self,
        batch: &mut Batch,
        finished: Finished,
        transcript: &[Message],
        message: &AssistantMessage,
    ) -> Option<(usize, ToolOutput, bool)> {
        let Finished {
            origin,
            call,
            scope,
            result,
        } = finished;
        batch.release_waits(&call.id);
        self.end_scope(batch, scope).await;
        let (mut output, is_error) = match result {
            Ok(output) => (output, false),
            Err(ToolError::Output(output)) => (*output, true),
            Err(error) => (ToolOutput::text(error.to_string()), true),
        };
        let view = ToolResultView {
            call: &call,
            is_error,
            transcript,
            message,
        };
        let mut failures: Failures = Vec::new();
        for plugin in &mut self.sink.plugins {
            if let Err(error) = plugin
                .run
                .after_tool_result(&view, &mut output, &plugin.ctx)
                .await
            {
                failures.push((plugin.ctx.plugin().into(), describe(&error)));
            }
        }
        self.sink.report_failures(&failures).await;
        self.sink
            .emit_tool_end(&call.id, output.clone(), is_error, origin.parent())
            .await;
        match origin {
            Origin::Batch(index) => Some((index, output, is_error)),
            Origin::Nested { scope, reply, .. } => {
                let _ = reply.send(if is_error {
                    Err(ToolError::output(output))
                } else {
                    Ok(output)
                });
                if let Some(parent) = batch.scopes.get_mut(&scope) {
                    parent.calls.returned();
                }
                self.start_waiting(batch, scope);
                batch.forget(scope);
                None
            }
        }
    }

    /// Repairs and validates the arguments of a call to `tool` (or
    /// answers with why there is no tool), and runs the `before_tool`
    /// hooks.
    pub(super) async fn prepare(
        &mut self,
        tool: Result<LoopTool, String>,
        id: &str,
        name: &str,
        args: Value,
        parent: Option<&str>,
    ) -> Prepared {
        if self.sink.cancel.is_cancelled() {
            return Prepared::Immediate(ToolOutput::text(CANCELLED));
        }
        let tool = match tool {
            Ok(tool) => tool,
            Err(message) => {
                return Prepared::Immediate(ToolOutput::text(message));
            }
        };
        let raw = tool.tool.prepare_arguments(args);
        let args = match tool.schema.validate(&raw) {
            Ok(args) => args,
            Err(error) => {
                return Prepared::Immediate(ToolOutput::text(
                    error.to_string(),
                ));
            }
        };
        let mut call_seen = ToolCall {
            id: id.to_owned(),
            name: name.to_owned(),
            args,
            parent: parent.map(str::to_owned),
        };
        for plugin in &mut self.sink.plugins {
            let before = call_seen.args.clone();
            match plugin.run.before_tool(&mut call_seen, &plugin.ctx).await {
                Ok(Decision::Allow) => {}
                Ok(Decision::Block(reason)) => {
                    return Prepared::Immediate(ToolOutput::text(reason));
                }
                Err(error) => {
                    return Prepared::Immediate(ToolOutput::text(describe(
                        &error,
                    )));
                }
            }
            if call_seen.args != before {
                // Changed arguments must still satisfy the tool's schema.
                match tool.schema.validate(&call_seen.args) {
                    Ok(args) => call_seen.args = args,
                    Err(error) => {
                        return Prepared::Immediate(ToolOutput::text(
                            error.to_string(),
                        ));
                    }
                }
            }
        }
        Prepared::Ready {
            tool,
            call: call_seen,
        }
    }

    /// Starts the next group of calls once nothing runs. Once the run is
    /// cancelled, calls are skipped instead of started, so groups are
    /// taken until one starts a call or none is left.
    pub(super) fn launch(
        &self,
        groups: &mut VecDeque<Vec<Ready>>,
        batch: &mut Batch,
        skipped: &mut Vec<(usize, ToolCall)>,
    ) {
        while batch.pending.is_empty()
            && let Some(group) = groups.pop_front()
        {
            for (index, tool, call) in group {
                if self.sink.cancel.is_cancelled() {
                    skipped.push((index, call));
                    continue;
                }
                self.start_call(
                    batch,
                    tool,
                    call,
                    self.sink.cancel.clone(),
                    Origin::Batch(index),
                );
            }
        }
    }

    /// Starts a call with `cancel` as its token, and opens the scope of
    /// the nested calls it makes.
    pub(super) fn start_call(
        &self,
        batch: &mut Batch,
        tool: LoopTool,
        call: ToolCall,
        cancel: CancellationToken,
        origin: Origin,
    ) {
        let key = batch.next_scope;
        batch.next_scope += 1;
        let open = Arc::new(AtomicBool::new(true));
        let id: Arc<str> = call.id.as_str().into();
        batch.scopes.insert(
            key,
            Scope {
                id: id.clone(),
                open: open.clone(),
                children: cancel.child_token(),
                made: 0,
                calls: Calls::default(),
            },
        );
        let ctx = ToolCtx {
            cancel,
            updates: ToolUpdates::new(id.clone(), batch.updates.clone()),
            run: self.sink.run.clone(),
            plugin: tool
                .owner
                .and_then(|owner| self.sink.plugins.get(owner))
                .map(|plugin| plugin.ctx.clone()),
            nesting: Some(Nesting {
                scope: key,
                open: open.clone(),
                requests: batch.requests.clone(),
                tools: self.tools.clone(),
            }),
        };
        let args = call.args.clone();
        let tool = tool.tool;
        if let Origin::Nested { ref parent, .. } = origin {
            batch
                .active_children
                .entry(parent.clone())
                .or_default()
                .push(id.clone());
        }
        // A call that changes a file takes its place after the last one
        // made to change it, here, in the order the calls were made.
        let (before, ended) = match tool.mutates(&args) {
            Some(path) => match batch.register_mutation(path, id) {
                Ok((before, ended)) => (before, Some(ended)),
                Err(message) => {
                    open.store(false, Ordering::SeqCst);
                    batch.pending.push(Box::pin(async move {
                        Finished {
                            origin,
                            call,
                            scope: key,
                            result: Err(ToolError::Message(message)),
                        }
                    }));
                    return;
                }
            },
            None => (Vec::new(), None),
        };
        // A task of its own, so it keeps running while the loop awaits a
        // hook: a hook may wait on what the call holds, as the Luau
        // plugins' hooks wait on the run state their tools hold.
        let running = Running(tokio::spawn(async move {
            let _ended = ended;
            let updates = ctx.updates.clone();
            if !before.is_empty() {
                let wait = futures_util::future::join_all(before);
                tokio::select! {
                    biased;
                    () = ctx.cancel.cancelled() => {
                        updates.close();
                        open.store(false, Ordering::SeqCst);
                        return Err(ToolError::output(ToolOutput::text(
                            CANCELLED,
                        )));
                    }
                    _ = wait => {}
                }
            }
            let result = tool.call(args, ctx).await;
            updates.close();
            open.store(false, Ordering::SeqCst);
            result
        }));
        batch.pending.push(Box::pin(async move {
            let result = running.await;
            Finished {
                origin,
                call,
                scope: key,
                result,
            }
        }));
    }
}

/// A call's task, aborted when the batch drops it.
struct Running(tokio::task::JoinHandle<Result<ToolOutput, ToolError>>);

impl std::future::Future for Running {
    type Output = Result<ToolOutput, ToolError>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        std::pin::Pin::new(&mut self.0).poll(cx).map(|joined| {
            joined.unwrap_or_else(|error| Err(ToolError::Join(error)))
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}
