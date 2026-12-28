//! Decode arguments at the model boundary. Nested tools and plugins
//! already speak the tool's schema. Neither path changes JSON types.

use std::fmt;

use jsonschema::{Validator, error::ValidationErrorKind};
use serde_json::Value;

use crate::schema::StrictSchema;

/// The parameters the model sees determine how its answers are read.
#[derive(Debug)]
enum Declaration {
    Original(Value),
    Strict(StrictSchema),
}

pub struct ArgumentSchema {
    declaration: Declaration,
    validator: Validator,
}

impl fmt::Debug for ArgumentSchema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArgumentSchema")
            .field("declaration", &self.declaration)
            .finish_non_exhaustive()
    }
}

/// A schema that failed to compile.
#[derive(Debug, Clone, thiserror::Error)]
#[error("invalid tool argument schema: {0}")]
pub struct SchemaError(String);

/// The path and reason a tool rejected its arguments, as shown to the model.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ValidationError {
    message: String,
}

impl ArgumentSchema {
    /// Compiles `schema`. Fails only if `schema` is not a valid JSON
    /// Schema document.
    pub fn new(schema: &Value) -> Result<Self, SchemaError> {
        let validator = jsonschema::validator_for(schema)
            .map_err(|error| SchemaError(error.to_string()))?;
        let declaration = match StrictSchema::new(schema) {
            Ok(strict) => Declaration::Strict(strict),
            Err(_) => Declaration::Original(schema.clone()),
        };
        Ok(Self {
            declaration,
            validator,
        })
    }

    pub(crate) fn parameters(&self) -> (Value, bool) {
        match &self.declaration {
            Declaration::Original(schema) => (schema.clone(), false),
            Declaration::Strict(strict) => (strict.parameters().clone(), true),
        }
    }

    /// Only a strict model declaration encodes missing fields as null.
    pub fn parse_model(&self, args: Value) -> Result<Value, ValidationError> {
        if self.validator.is_valid(&args) {
            return Ok(args);
        }
        if let Declaration::Strict(strict) = &self.declaration {
            let decoded = strict.decode(&args);
            self.check(&decoded, &args)?;
            Ok(decoded)
        } else {
            Err(self.error(&args, &args))
        }
    }

    /// Check a nested call, plugin edit or structured result verbatim.
    pub fn check_value(&self, args: &Value) -> Result<(), ValidationError> {
        self.check(args, args)
    }

    fn check(
        &self,
        args: &Value,
        original: &Value,
    ) -> Result<(), ValidationError> {
        if self.validator.is_valid(args) {
            Ok(())
        } else {
            Err(self.error(args, original))
        }
    }

    fn error(&self, args: &Value, original: &Value) -> ValidationError {
        let errors = self
            .validator
            .iter_errors(args)
            .map(|error| format!("  - {}: {error}", format_error_path(&error)))
            .collect::<Vec<_>>()
            .join("\n");
        ValidationError {
            message: format!(
                "Validation failed:\n{errors}\n\nReceived arguments:\n{original:#}"
            ),
        }
    }
}

/// pi's `formatValidationPath`: the instance path with the leading `/`
/// dropped and the rest turned from JSON-pointer segments into dotted
/// ones, or `root` for the empty path. A missing-required-property error
/// names the property after its parent's path, since the instance path
/// itself points at the object, not at the (absent) property.
fn format_error_path(error: &jsonschema::ValidationError<'_>) -> String {
    let instance_path = error.instance_path().as_str();
    let base_path = instance_path.trim_start_matches('/').replace('/', ".");
    if let ValidationErrorKind::Required { property } = error.kind()
        && let Some(name) = property.as_str()
    {
        return if base_path.is_empty() {
            name.to_owned()
        } else {
            format!("{base_path}.{name}")
        };
    }
    if base_path.is_empty() {
        "root".to_owned()
    } else {
        base_path
    }
}
