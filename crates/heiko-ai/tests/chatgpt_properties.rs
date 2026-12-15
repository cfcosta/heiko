//! Properties of the Sign in with ChatGPT pieces that need no server:
//! the authorization URL, callback checks, error classification and the
//! credential record (`heiko_ai::chatgpt`).

use std::collections::HashMap;

use hegel::{
    TestCase,
    generators::{self as gs, Generator as _, PrintableGenerator},
};
use heiko_ai::chatgpt::{
    AUTHORIZE_URL,
    AccountId,
    AccountStatus,
    AuthorizeParams,
    CALLBACK_PATH,
    Callback,
    ChatGptError,
    Credentials,
    DYNAMIC_CLIENT_ID,
    HostId,
    RESOURCE,
    RedirectUri,
    Registration,
    SCOPES,
    query_pairs,
    read_callback,
};
use serde_json::json;
use url::Url;

fn client_id() -> impl PrintableGenerator<String> {
    gs::from_regex("oaiapp_[A-Za-z0-9]{1,24}").fullmatch(true)
}

fn some_text() -> impl PrintableGenerator<String> {
    gs::text().min_size(1).max_size(40)
}

fn map(url: &Url) -> HashMap<String, String> {
    let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    let map: HashMap<String, String> = pairs.iter().cloned().collect();
    assert_eq!(map.len(), pairs.len(), "no parameter twice");
    map
}

#[hegel::composite]
fn authorize_params(tc: &TestCase) -> AuthorizeParams {
    let client_id = tc.draw(gs::optional(client_id()));
    let returning = client_id.is_some();
    AuthorizeParams {
        client_id,
        host_id: HostId::new_uuid(),
        redirect_uri: RedirectUri::new(
            tc.draw(gs::integers::<u16>().min_value(1)),
            CALLBACK_PATH,
        ),
        state: tc.draw(some_text()),
        nonce: tc.draw(some_text()),
        code_challenge: tc
            .draw(gs::from_regex("[A-Za-z0-9_-]{43}").fullmatch(true)),
        id_token_hint: if returning {
            tc.draw(gs::optional(some_text()))
        } else {
            None
        },
        login_hint: if returning {
            tc.draw(gs::optional(some_text()))
        } else {
            None
        },
        ask_consent: tc.draw(gs::booleans()),
    }
}

#[hegel::test(test_cases = 300)]
fn the_authorize_url_carries_every_parameter_back(tc: TestCase) {
    let params = tc.draw(authorize_params().print_as_debug());
    let base = Url::parse(AUTHORIZE_URL).unwrap();
    let url = params.url(&base);
    assert_eq!(url.origin(), base.origin());
    assert_eq!(url.path(), "/api/accounts/authorize");
    let got = map(&url);
    let get = |name: &str| got.get(name).map(String::as_str);
    assert_eq!(get("response_type"), Some("code"));
    assert_eq!(
        get("client_id"),
        Some(params.client_id.as_deref().unwrap_or(DYNAMIC_CLIENT_ID))
    );
    // The name hint only on a first registration.
    assert_eq!(
        get("agent_name_hint"),
        params.client_id.is_none().then_some("heiko")
    );
    assert_eq!(get("ext_agent_host_id"), Some(params.host_id.as_str()));
    assert_eq!(
        get("redirect_uri"),
        Some(
            format!(
                "http://127.0.0.1:{}/auth/callback",
                params.redirect_uri.port
            )
            .as_str()
        )
    );
    assert_eq!(get("scope"), Some(SCOPES));
    assert_eq!(get("resource"), Some(RESOURCE));
    assert_eq!(get("state"), Some(params.state.as_str()));
    assert_eq!(get("nonce"), Some(params.nonce.as_str()));
    assert_eq!(get("code_challenge"), Some(params.code_challenge.as_str()));
    assert_eq!(get("code_challenge_method"), Some("S256"));
    assert_eq!(get("id_token_hint"), params.id_token_hint.as_deref());
    assert_eq!(get("login_hint"), params.login_hint.as_deref());
    assert_eq!(get("prompt"), params.ask_consent.then_some("consent"));
}

/// A redirect URL carrying `pairs`, as OpenAI would build it.
fn redirect(port: u16, pairs: &[(&str, &str)]) -> String {
    let mut url =
        Url::parse(&RedirectUri::new(port, CALLBACK_PATH).to_string()).unwrap();
    url.query_pairs_mut().extend_pairs(pairs);
    url.into()
}

fn returning(client_id: &str) -> Registration {
    Registration::Returning {
        account: AccountId::new(client_id, "sub"),
        client_id: client_id.to_owned(),
        subject: "sub".into(),
    }
}

#[hegel::test(test_cases = 300)]
fn a_callback_reads_back_what_was_sent(tc: TestCase) {
    let code = tc.draw(some_text());
    let state = tc.draw(some_text());
    let issued = tc.draw(client_id());
    let scope = tc.draw(gs::optional(some_text()));
    let port = tc.draw(gs::integers::<u16>().min_value(1));
    let mut pairs = vec![("code", code.as_str()), ("state", state.as_str())];
    if let Some(scope) = &scope {
        pairs.push(("scope", scope));
    }
    let with_client = {
        let mut pairs = pairs.clone();
        pairs.push(("client_id", &issued));
        pairs
    };
    let expected = Callback {
        code: code.clone(),
        client_id: issued.clone(),
        scope: scope.clone(),
    };
    let check = |returned: &str, registration: &Registration| {
        read_callback(&query_pairs(returned), &state, registration)
    };

    // A new registration needs the issued client id.
    let url = redirect(port, &with_client);
    assert!(check(&url, &Registration::New).is_ok_and(|got| got == expected));
    // Pasted as a query string, with or without its `?`, or as the
    // request target the browser asked for, with stray whitespace
    // around it, it reads the same.
    let query = Url::parse(&url).unwrap().query().unwrap().to_owned();
    let blank = tc.draw(gs::text().alphabet(" \t\n").max_size(2));
    for pasted in [
        query.clone(),
        format!("{blank}{query}{blank}"),
        format!("?{query}"),
        format!("{blank}/auth/callback?{query}{blank}"),
        format!("{blank}{url}{blank}"),
    ] {
        assert!(
            check(&pasted, &Registration::New).is_ok_and(|got| got == expected),
            "{pasted:?}"
        );
    }
    assert!(matches!(
        check(&redirect(port, &pairs), &Registration::New),
        Err(ChatGptError::RegistrationIncomplete)
    ));
    // A returning sign-in may omit it, but never change it.
    assert!(
        check(&redirect(port, &pairs), &returning(&issued))
            .is_ok_and(|got| got == expected)
    );
    assert!(check(&url, &returning(&issued)).is_ok_and(|got| got == expected));
    assert!(matches!(
        check(&url, &returning(&format!("{issued}x"))),
        Err(ChatGptError::ClientMismatch { .. })
    ));
}

#[hegel::test(test_cases = 300)]
fn any_other_state_is_refused_first(tc: TestCase) {
    let state = tc.draw(some_text());
    let other = tc.draw(some_text());
    tc.assume(state != other);
    let error = tc.draw(gs::optional(gs::sampled_from(vec![
        "access_denied".to_owned(),
        "server_error".to_owned(),
    ])));
    let mut pairs = vec![
        ("state", other.as_str()),
        ("code", "c"),
        ("client_id", "oaiapp_1"),
    ];
    if let Some(error) = &error {
        pairs.push(("error", error));
    }
    let returned = redirect(1455, &pairs);
    assert!(matches!(
        read_callback(&query_pairs(&returned), &state, &Registration::New),
        Err(ChatGptError::StateMismatch)
    ));
    // With the right state, a declined consent stops the attempt.
    let declined =
        redirect(1455, &[("state", &state), ("error", "access_denied")]);
    assert!(matches!(
        read_callback(&query_pairs(&declined), &state, &Registration::New),
        Err(ChatGptError::ConsentDeclined)
    ));
}

#[hegel::composite]
fn credentials(tc: &TestCase) -> Credentials {
    let token = || gs::from_regex("tok_[A-Za-z0-9]{8,24}").fullmatch(true);
    Credentials {
        label: tc.draw(some_text()),
        email: tc.draw(gs::optional(some_text())),
        issuer: "https://auth.openai.com".into(),
        subject: tc.draw(some_text()),
        client_id: tc.draw(client_id()),
        ext_agent_host_id: HostId::new_uuid(),
        id_token: tc.draw(gs::optional(token())),
        access_token: tc.draw(gs::optional(token())),
        refresh_token: tc.draw(gs::optional(token())),
        token_type: Some("Bearer".into()),
        expires_in: tc.draw(gs::optional(gs::integers::<u64>())),
        expires_at: tc.draw(gs::optional(gs::integers::<u64>())),
        earliest_refresh_at: None,
        scopes: tc.draw(gs::vecs(some_text()).max_size(6)),
        saved_at: "2026-09-29T00:00:00Z".into(),
    }
}

#[hegel::test(test_cases = 200)]
fn a_record_round_trips_and_never_prints_tokens(tc: TestCase) {
    let record = tc.draw(credentials().print_as_debug());
    let text = serde_json::to_string(&record).unwrap();
    let back: Credentials = serde_json::from_str(&text).unwrap();
    assert_eq!(back, record);
    let debug = format!("{record:?}");
    for token in [
        &record.id_token,
        &record.access_token,
        &record.refresh_token,
    ]
    .into_iter()
    .flatten()
    {
        assert!(!debug.contains(token.as_str()));
    }
    assert_eq!(
        back.id(),
        AccountId::new(&record.client_id, &record.subject)
    );
}

/// Unix seconds a clock could show; `now + 5 minutes` cannot overflow.
fn clock() -> impl PrintableGenerator<u64> {
    gs::integers::<u64>().max_value(1 << 62)
}

/// The restatement `needs_refresh` is held to: no usable access token,
/// or an expired one, always refreshes; inside the five-minute margin
/// it waits for `earliest_refresh_at`; before the margin it never does.
fn should_refresh(record: &Credentials, now: u64) -> bool {
    let (Some(_), Some(expires)) = (&record.access_token, record.expires_at)
    else {
        return true;
    };
    if now >= expires {
        return true;
    }
    let near = expires - now <= 300;
    near && record
        .earliest_refresh()
        .is_none_or(|earliest| now >= earliest)
}

#[hegel::test(test_cases = 500)]
fn a_refresh_is_due_by_expiry_margin_and_earliest_time(tc: TestCase) {
    let mut record = tc.draw(credentials().print_as_debug());
    let now = tc.draw(clock());
    // Draw the expiry near `now` often: the margin is where the logic is.
    record.expires_at = tc.draw(gs::optional(hegel::one_of!(
        clock(),
        gs::integers::<i64>()
            .min_value(-400)
            .max_value(400)
            .map(move |delta| now.saturating_add_signed(delta)),
    )));
    record.earliest_refresh_at = tc.draw(gs::optional(hegel::one_of!(
        clock().map(|n| json!(n)),
        clock().map(|n| json!(n.to_string())),
        gs::just(json!("soon")),
        gs::just(json!(-5)),
        gs::just(json!(1.5)),
        gs::just(json!(null)),
    )));
    // A third of the time, a usable token inside the margin, at its edge
    // too, with the earliest refresh time at `now` or either side of it:
    // where "not yet" turns into "go ahead".
    if tc.draw(gs::weighted_booleans(0.3)) {
        tc.event("inside the margin, earliest time near now");
        record.access_token = Some("tok_live".into());
        let left = tc.draw(hegel::one_of!(
            gs::integers::<u64>().min_value(1).max_value(301),
            gs::sampled_from(vec![299, 300, 301]),
        ));
        record.expires_at = Some(now + left);
        let earliest = now.saturating_add_signed(
            tc.draw(gs::integers::<i64>().min_value(-2).max_value(2)),
        );
        record.earliest_refresh_at = Some(if tc.draw(gs::booleans()) {
            json!(earliest)
        } else {
            json!(earliest.to_string())
        });
    }
    assert_eq!(
        record.needs_refresh(now),
        should_refresh(&record, now),
        "{record:?} {:?} at {now}",
        record.earliest_refresh_at
    );
}

/// `earliest_refresh_at` counts only as a non-negative integer, or a
/// string holding one.
#[hegel::test(test_cases = 300)]
fn the_earliest_refresh_reads_integers_and_integer_strings(tc: TestCase) {
    let mut record = tc.draw(credentials().print_as_debug());
    let n = tc.draw(gs::integers::<u64>());
    let blanks = tc.draw(gs::text().alphabet(" \t").max_size(2));
    for (given, want) in [
        (json!(n), Some(n)),
        (json!(format!("{blanks}{n}{blanks}")), Some(n)),
        (json!(format!("-{}", n.max(1))), None),
        (json!(n as f64 + 0.5), None),
        (json!("never"), None),
        (json!(null), None),
        (json!([n]), None),
    ] {
        record.earliest_refresh_at = Some(given.clone());
        assert_eq!(record.earliest_refresh(), want, "{given}");
    }
}

/// Signing out forgets every token and leaves the registration; a dead
/// session keeps only the ID token. Either way the account reads as
/// signed out, and a record with a token reads as signed in with
/// whatever plan usage its scopes grant.
#[hegel::test(test_cases = 300)]
fn clearing_tokens_signs_the_account_out_and_keeps_its_registration(
    tc: TestCase,
) {
    let record = tc.draw(credentials().print_as_debug());
    let expected = if record.has_tokens() {
        AccountStatus::SignedIn(record.plan_usage())
    } else {
        AccountStatus::SignedOut
    };
    assert_eq!(record.status(), expected);
    assert_eq!(
        record.has_tokens(),
        record.access_token.is_some() || record.refresh_token.is_some()
    );

    let mut session = record.clone();
    session.clear_session();
    assert_eq!(session.status(), AccountStatus::SignedOut);
    assert_eq!(session.id_token, record.id_token);
    assert!(session.needs_refresh(tc.draw(clock())));

    let mut signed_out = record.clone();
    signed_out.clear_tokens();
    assert_eq!(signed_out.status(), AccountStatus::SignedOut);
    assert_eq!(signed_out.id_token, None);
    assert_eq!(
        (
            &signed_out.label,
            &signed_out.client_id,
            &signed_out.subject
        ),
        (&record.label, &record.client_id, &record.subject)
    );
    assert_eq!(signed_out.id(), record.id());
    assert_eq!(signed_out.plan_usage(), record.plan_usage());
}
