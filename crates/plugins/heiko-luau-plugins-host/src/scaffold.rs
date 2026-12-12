//! `heiko-plugin new` (ADR 0053): a package that loads and passes its own
//! tests from the start, a person's or one of heiko's own.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use crate::built_in::LIST;

/// Whether `name` may name a package: lowercase words joined by `-`, and
/// for one of heiko's own, beginning `heiko-`.
pub fn check_name(name: &str, built_in: bool) -> Result<(), String> {
    let words = !name.is_empty()
        && name.split('-').all(|word| {
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
        && name.starts_with(|c: char| c.is_ascii_lowercase());
    if !words {
        return Err(format!(
            "{name:?} is not a package's name: lowercase words joined by `-`"
        ));
    }
    if built_in && !name.starts_with("heiko-") {
        return Err(format!(
            "{name}: a plugin heiko comes with begins `heiko-`"
        ));
    }
    Ok(())
}

/// Writes the package `name` into `dir`: `dir/name`, which must not be
/// there. It blocks.
pub fn write(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let tool = format!("{}_greet", name.replace('-', "_"));
    let files = [
        ("heiko.toml", manifest(name)),
        ("src/plugin.luau", plugin(name, &tool)),
        ("tests/plugin.luau", tests(&tool)),
        ("README.md", readme(name)),
    ];
    write_files(dir, name, &files)
}

/// Creates a fresh package folder and writes all its template files.
pub fn write_files(
    dir: &Path,
    name: &str,
    files: &[(&str, String)],
) -> Result<PathBuf, String> {
    check_name(name, false)?;
    let folder = dir.join(name);
    fs::create_dir_all(dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?;
    fs::create_dir(&folder).map_err(|error| match error.kind() {
        ErrorKind::AlreadyExists => {
            format!("{} is there already", folder.display())
        }
        _ => format!("{}: {error}", folder.display()),
    })?;
    let result = files.iter().try_for_each(|(path, text)| {
        let at = folder.join(path);
        if let Some(parent) = at.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("{}: {error}", parent.display()))?;
        }
        fs::write(&at, text)
            .map_err(|error| format!("{}: {error}", at.display()))
    });
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&folder);
        return Err(error);
    }
    Ok(folder)
}

/// Adds `name` to the list in `plugins`' `built-in.toml`, last. It
/// blocks.
pub fn list(plugins: &Path, name: &str) -> Result<(), String> {
    let path = plugins.join(LIST);
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if text.contains(&format!("\"{name}\"")) {
        return Err(format!("{} lists {name} already", path.display()));
    }
    let end = text
        .rfind(']')
        .ok_or_else(|| format!("{} has no list of plugins", path.display()))?;
    let (head, tail) = text.split_at(end);
    let text = format!("{}  \"{name}\",\n{tail}", head.trim_end_matches(' '));
    std::fs::write(&path, text)
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// The folder of heiko's own plugins in the checkout `here` is in: the
/// nearest `plugins/` holding a `built-in.toml`, up from `here`.
pub fn checkout_plugins(here: &Path) -> Result<PathBuf, String> {
    here.ancestors()
        .map(|dir| dir.join("plugins"))
        .find(|plugins| plugins.join(LIST).is_file())
        .ok_or_else(|| {
            format!(
                "{} is in no checkout of heiko: no plugins/{LIST} above it",
                here.display()
            )
        })
}

fn manifest(name: &str) -> String {
    format!(
        "name = \"{name}\"\nversion = \"0.1.0\"\n\
         description = \"What {name} does, in a line.\"\n"
    )
}

fn plugin(name: &str, tool: &str) -> String {
    format!(
        r#"-- {name}: a tool that greets, counting how many it greeted, with a
-- tool step, status line, and a button that starts the count again. Every hook
-- takes `(input, model, env)`: `model` is the plugin's own, changed in
-- place; `env` says the run, the time and the settings. An effect is a
-- command: `heiko.await(heiko.cmd...)` / `heiko.try(...)` for one that answers,
-- `heiko.give(...)` for one that needs none.
local heiko = require("heiko")
local ui = heiko.ui

return heiko.plugin({{
	tools = {{
		{tool} = {{
			kind = "people",
			subject = "name",
			description = "Greets someone by name.",
			parameters = {{
				type = "object",
				properties = {{ name = {{ type = "string" }} }},
				required = {{ "name" }},
				additionalProperties = false,
			}},
			call = function(args, model)
				local who = heiko.text.trim(args.name)
				if who == "" then
					error("`name` must not be blank", 0)
				end
				model.greeted = (model.greeted or 0) + 1
				return "Hello, " .. who .. "!"
			end,
			step = function(input)
				return {{
					subject = heiko.text.trim(input.call.name),
					receipt = {{ ui.receipt.stamp("greeted", "good") }},
				}}
			end,
		}},
	}},
	actions = {{
		reset = function(_, model)
			model.greeted = 0
		end,
	}},
	view = function(model)
		local greeted = model.greeted or 0
		if greeted == 0 then
			return {{}}
		end
		local label = heiko.count.plural(greeted, "greeting")
		return {{
			status = ui.status_line("greeted", label),
			inspector = ui.row({{ ui.text(label), ui.button("Start again", "reset") }}),
		}}
	end,
}})
"#
    )
}

fn tests(tool: &str) -> String {
    format!(
        r#"-- The tool greets by name and counts it; the button starts the count
-- again.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

t.case("it greets by name, builds a step, and resets", function()
	local run = t.run({{}})
	t.equal(run:tool("{tool}", {{ name = "  Ada  " }}), "Hello, Ada!")
	t.equal(run.state.greeted, 1)
	t.equal(run:view().status.detail, "1 greeting")
	t.equal(run:step("{tool}", {{ name = "Ada" }}, "Hello, Ada!").subject, "Ada")
	t.errors(function()
		run:tool("{tool}", {{ name = "   " }})
	end, "blank")
	local buttons = t.ui.find(run:view().inspector, "button")
	t.equal(#buttons, 1)
	local reset = buttons[1]
	t.equal(reset.label, "Start again")
	t.equal(reset.action, "reset")
	run:action(reset.action, reset.args or {{}})
	t.equal(run.state.greeted, 0)
	t.equal(run:view(), {{}})
end)

t.property("every non-blank greeting names who it greets", function(draw)
	local name = draw(g.text({{ min = 1, max = 20 }}))
	local trimmed = heiko.text.trim(name)
	t.assume(trimmed ~= "")
	t.equal(t.run({{}}):tool("{tool}", {{ name = name }}), "Hello, " .. trimmed .. "!")
end)
"#
    )
}

fn readme(name: &str) -> String {
    format!(
        "# {name}\n\nWhat {name} does, and for whom.\n\n## Testing\n\n\
         ```sh\nheiko-plugin test {name}             # its tests\n\
         heiko-plugin check {name}            # what it declares and reaches\n\
         heiko-plugin types --out heiko.d.luau  # Luau LSP type definitions\n```\n"
    )
}
