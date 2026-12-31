//! Agents' faces (ADR 0093): one shape for each name, with eyes that open
//! while it works.

use rune::Icon;

pub(crate) static CALM: [Icon; 10] = [
    Icon {
        name: "heiko-face-0",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="11.1" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/><rect x="25.3" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><rect x="3" y="3" width="38" height="38" rx="12"/></g>"##,
    },
    Icon {
        name: "heiko-face-1",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="11.1" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/><rect x="25.3" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><circle cx="22" cy="22" r="19.5"/></g>"##,
    },
    Icon {
        name: "heiko-face-2",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="11.1" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/><rect x="25.3" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><path d="M22 6 36 14v16L22 38 8 30V14z" stroke="currentColor" stroke-width="7" stroke-linejoin="round"/></g>"##,
    },
    Icon {
        name: "heiko-face-3",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="11.1" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/><rect x="25.3" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><circle cx="13.5" cy="13.5" r="11"/><circle cx="30.5" cy="13.5" r="11"/><circle cx="13.5" cy="30.5" r="11"/><circle cx="30.5" cy="30.5" r="11"/><path d="M12 12h20v20H12z"/></g>"##,
    },
    Icon {
        name: "heiko-face-4",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="11.1" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/><rect x="25.3" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><rect x="2" y="4" width="40" height="19" rx="9.5"/><rect x="2" y="21" width="40" height="19" rx="9.5"/><path d="M10 18h24v8H10z"/></g>"##,
    },
    Icon {
        name: "heiko-face-5",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="11.1" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/><rect x="25.3" y="20.5" width="7.6" height="3" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><path d="M6 38V22a16 16 0 0 1 32 0v16z" stroke="currentColor" stroke-width="5" stroke-linejoin="round"/></g>"##,
    },
    Icon {
        name: "heiko-face-6",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="11.1" y="19.5" width="7.6" height="3" rx="1.4" fill="#000"/><rect x="25.3" y="19.5" width="7.6" height="3" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><path d="M22 5 37 10v12c0 9-7 14-15 17C14 36 7 31 7 22V10z" stroke="currentColor" stroke-width="5" stroke-linejoin="round"/></g>"##,
    },
    Icon {
        name: "heiko-face-7",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="11.1" y="22.5" width="7.6" height="3" rx="1.4" fill="#000"/><rect x="25.3" y="22.5" width="7.6" height="3" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><path d="M22 5C32 5 40 14 40 25c0 9-7 14-18 14S4 34 4 25C4 14 12 5 22 5z"/></g>"##,
    },
    Icon {
        name: "heiko-face-8",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="11.1" y="26.5" width="7.6" height="3" rx="1.4" fill="#000"/><rect x="25.3" y="26.5" width="7.6" height="3" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><path d="M22 6 38 36H6z" stroke="currentColor" stroke-width="8" stroke-linejoin="round"/></g>"##,
    },
    Icon {
        name: "heiko-face-9",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="11.1" y="21.5" width="7.6" height="3" rx="1.4" fill="#000"/><rect x="25.3" y="21.5" width="7.6" height="3" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><rect x="3" y="10" width="38" height="26" rx="13"/><circle cx="14" cy="12" r="7"/><circle cx="30" cy="12" r="7"/></g>"##,
    },
];

pub(crate) static WORKING: [Icon; 10] = [
    Icon {
        name: "heiko-face-0-working",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="14.1" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/><rect x="25.3" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><rect x="3" y="3" width="38" height="38" rx="12"/></g>"##,
    },
    Icon {
        name: "heiko-face-1-working",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="14.1" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/><rect x="25.3" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><circle cx="22" cy="22" r="19.5"/></g>"##,
    },
    Icon {
        name: "heiko-face-2-working",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="14.1" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/><rect x="25.3" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><path d="M22 6 36 14v16L22 38 8 30V14z" stroke="currentColor" stroke-width="7" stroke-linejoin="round"/></g>"##,
    },
    Icon {
        name: "heiko-face-3-working",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="14.1" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/><rect x="25.3" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><circle cx="13.5" cy="13.5" r="11"/><circle cx="30.5" cy="13.5" r="11"/><circle cx="13.5" cy="30.5" r="11"/><circle cx="30.5" cy="30.5" r="11"/><path d="M12 12h20v20H12z"/></g>"##,
    },
    Icon {
        name: "heiko-face-4-working",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="14.1" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/><rect x="25.3" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><rect x="2" y="4" width="40" height="19" rx="9.5"/><rect x="2" y="21" width="40" height="19" rx="9.5"/><path d="M10 18h24v8H10z"/></g>"##,
    },
    Icon {
        name: "heiko-face-5-working",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="14.1" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/><rect x="25.3" y="16.0" width="4.6" height="12" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><path d="M6 38V22a16 16 0 0 1 32 0v16z" stroke="currentColor" stroke-width="5" stroke-linejoin="round"/></g>"##,
    },
    Icon {
        name: "heiko-face-6-working",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="14.1" y="15.0" width="4.6" height="12" rx="1.4" fill="#000"/><rect x="25.3" y="15.0" width="4.6" height="12" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><path d="M22 5 37 10v12c0 9-7 14-15 17C14 36 7 31 7 22V10z" stroke="currentColor" stroke-width="5" stroke-linejoin="round"/></g>"##,
    },
    Icon {
        name: "heiko-face-7-working",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="14.1" y="18.0" width="4.6" height="12" rx="1.4" fill="#000"/><rect x="25.3" y="18.0" width="4.6" height="12" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><path d="M22 5C32 5 40 14 40 25c0 9-7 14-18 14S4 34 4 25C4 14 12 5 22 5z"/></g>"##,
    },
    Icon {
        name: "heiko-face-8-working",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="14.1" y="22.0" width="4.6" height="12" rx="1.4" fill="#000"/><rect x="25.3" y="22.0" width="4.6" height="12" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><path d="M22 6 38 36H6z" stroke="currentColor" stroke-width="8" stroke-linejoin="round"/></g>"##,
    },
    Icon {
        name: "heiko-face-9-working",
        view: 44.0,
        body: r##"<mask id="eyes"><rect width="44" height="44" fill="#fff"/><rect x="14.1" y="17.0" width="4.6" height="12" rx="1.4" fill="#000"/><rect x="25.3" y="17.0" width="4.6" height="12" rx="1.4" fill="#000"/></mask><g mask="url(#eyes)" fill="currentColor"><rect x="3" y="10" width="38" height="26" rx="13"/><circle cx="14" cy="12" r="7"/><circle cx="30" cy="12" r="7"/></g>"##,
    },
];
