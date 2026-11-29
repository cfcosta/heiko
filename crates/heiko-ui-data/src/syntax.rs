//! Language identifiers shared by plugins and the interface (ADR 0055).
//! Tree-sitter highlighting lives in `heiko-ui-kit::syntax`.

/// The languages the interface highlights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    Bash,
    Go,
    JavaScript,
    Json,
    Luau,
    Markdown,
    Nix,
    Python,
    Rust,
    Toml,
    Tsx,
    TypeScript,
}

impl Lang {
    /// Every language, for tests and the configurations.
    pub const ALL: [Lang; 12] = [
        Lang::Bash,
        Lang::Go,
        Lang::JavaScript,
        Lang::Json,
        Lang::Luau,
        Lang::Markdown,
        Lang::Nix,
        Lang::Python,
        Lang::Rust,
        Lang::Toml,
        Lang::Tsx,
        Lang::TypeScript,
    ];

    /// The language of a file, by its extension or its name.
    pub fn of_path(path: &str) -> Option<Self> {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        match name {
            "flake.lock" => return Some(Lang::Json),
            "Cargo.lock" => return Some(Lang::Toml),
            // direnv's, which it runs with bash.
            ".envrc" => return Some(Lang::Bash),
            _ => {}
        }
        let (_, ext) = name.rsplit_once('.')?;
        Self::of_name(ext)
    }

    /// The language a fenced block's tag or an extension names.
    pub fn of_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "sh" | "bash" | "zsh" | "shell" | "console" => Lang::Bash,
            "go" => Lang::Go,
            "js" | "jsx" | "mjs" | "cjs" | "javascript" => Lang::JavaScript,
            "json" | "jsonc" | "json5" => Lang::Json,
            "luau" | "lua" => Lang::Luau,
            "md" | "markdown" => Lang::Markdown,
            "nix" => Lang::Nix,
            "py" | "pyi" | "python" => Lang::Python,
            "rs" | "rust" => Lang::Rust,
            "toml" => Lang::Toml,
            "tsx" => Lang::Tsx,
            "ts" | "mts" | "cts" | "typescript" => Lang::TypeScript,
            _ => return None,
        })
    }
}
