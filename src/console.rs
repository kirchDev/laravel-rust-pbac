use laravel::console::{Console, clap, command};

use crate::context::{Context, Place, describe};
use crate::error::PbacError;
use crate::has_roles::{self, RoleAssignment};
use crate::key::Key;
use crate::models::{RoleRef, settings};
use crate::pbac::Pbac;
use crate::target::Target;

/// The arguments `pbac:role:assign` and `pbac:role:revoke` share.
#[derive(clap::Args)]
struct RoleArguments {
    /// Key of the model that holds the role.
    identifier: String,
    /// Name of the role.
    role: String,
    /// Look the role up among the global roles.
    #[arg(long)]
    global: bool,
    /// Morph type of the model the role belongs to, such as `organisation`. Needs --context-id.
    #[arg(long)]
    context_type: Option<String>,
    /// Key of the model the role belongs to. Needs --context-type.
    #[arg(long)]
    context_id: Option<String>,
    /// Morph type of the model that holds the role, such as `user`. Defaults to
    /// `PbacConfig::default_morph`.
    #[arg(long = "type")]
    morph: Option<String>,
    /// Limit inheritance to members with this role of the holder.
    #[arg(long)]
    only_for_role: Option<String>,
}

/// Assign a role to a model.
#[derive(clap::Parser)]
#[command(name = "pbac:role:assign")]
pub struct AssignRole {
    #[command(flatten)]
    arguments: RoleArguments,
}

/// Revoke a role from a model.
#[derive(clap::Parser)]
#[command(name = "pbac:role:revoke")]
pub struct RevokeRole {
    #[command(flatten)]
    arguments: RoleArguments,
}

/// List, enable, disable or delete stored access policies.
#[derive(clap::Parser)]
#[command(name = "pbac:policy")]
pub struct PolicyCommand {
    /// Enable the entry with this ID.
    #[arg(long, conflicts_with_all = ["disable", "delete"])]
    enable: Option<String>,
    /// Disable the entry with this ID.
    #[arg(long, conflicts_with = "delete")]
    disable: Option<String>,
    /// Delete the entry with this ID.
    #[arg(long)]
    delete: Option<String>,
    /// Delete without asking for confirmation.
    #[arg(long)]
    force: bool,
}

#[command]
impl PolicyCommand {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let pbac = laravel::resolve::<Pbac>().await?;
        let store = pbac.policies();
        let (input, enabled) = match (self.enable, self.disable, self.delete) {
            (Some(id), _, _) => (id, Some(true)),
            (_, Some(id), _) => (id, Some(false)),
            (_, _, Some(id)) => (id, None),
            (None, None, None) => {
                console.table(
                    ["ID", "Name", "Audience", "Context", "Enabled"],
                    store.entries().await?.into_iter().map(|entry| {
                        [
                            entry.id.to_string(),
                            entry.name,
                            entry.applies_to,
                            entry
                                .context
                                .map_or_else(|| "Global".to_owned(), |context| context.to_string()),
                            if entry.enabled { "Yes" } else { "No" }.to_owned(),
                        ]
                    }),
                );
                return Ok(());
            }
        };
        let id = match store.parse_id(&input) {
            Ok(id) => id,
            Err(error) => return fail(console, error),
        };
        let (result, message) = if let Some(enabled) = enabled {
            (
                store.set_enabled(&id, enabled).await,
                if enabled { "Enabled" } else { "Disabled" },
            )
        } else {
            if !self.force
                && !console
                    .confirm(format!("Delete policy entry [{id}]?"))
                    .default(false)
                    .await?
            {
                return fail(console, PbacError::PolicyConfirmationRequired);
            }
            (store.delete(&id).await, "Deleted")
        };
        if let Err(error) = result {
            return fail(console, error);
        }
        console.info(format!("{message} policy entry [{id}]."));
        Ok(())
    }
}

#[command]
impl AssignRole {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        change(self.arguments, Change::Assign, console).await
    }
}

#[command]
impl RevokeRole {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        change(self.arguments, Change::Revoke, console).await
    }
}

enum Change {
    Assign,
    Revoke,
}

/// The one place the flags name. A place is never inferred: a forgotten flag must not silently
/// pick a global role.
fn place(arguments: &RoleArguments) -> Result<Place, PbacError> {
    match (
        arguments.global,
        arguments.context_type.as_deref(),
        arguments.context_id.as_deref(),
    ) {
        (true, None, None) => Ok(Place::Global),
        (true, ..) => Err(PbacError::InvalidPlace(
            "Pass either --global or --context-type=<type> --context-id=<id>, not both.",
        )),
        (false, Some(morph), Some(id)) if !morph.is_empty() && !id.is_empty() => {
            Ok(Place::Context(Context::new(morph, id)))
        }
        (false, None, None) => Err(PbacError::InvalidPlace(
            "A place is required: pass --global for a global role, or --context-type=<type> \
             --context-id=<id> for a role of that context.",
        )),
        (false, ..) => Err(PbacError::InvalidPlace(
            "--context-type and --context-id need each other.",
        )),
    }
}

async fn change(
    arguments: RoleArguments,
    change: Change,
    console: &mut Console,
) -> laravel::Result<()> {
    let config = settings();
    let place = match place(&arguments) {
        Ok(place) => place,
        Err(error) => return fail(console, error),
    };

    let morph = arguments
        .morph
        .unwrap_or_else(|| config.default_morph.clone());
    let actor = Target::from_key(
        morph,
        &Key::parse(&arguments.identifier, config.keys.model_morph),
        config.keys.model_morph,
    );

    let role = match arguments.only_for_role {
        Some(limit) => RoleAssignment::only_for(arguments.role, limit),
        None => RoleAssignment::from(RoleRef::Name(arguments.role)),
    };
    let changed = match change {
        Change::Assign => has_roles::assign(actor.clone(), role, place).await,
        Change::Revoke => has_roles::remove(actor.clone(), role, place).await,
    };
    if let Err(error) = changed {
        return fail(console, error);
    }

    let roles = has_roles::roles(actor).await?;
    if roles.is_empty() {
        console.info("No roles assigned.");
    } else {
        console.table(
            ["Role", "Context"],
            roles
                .into_iter()
                .map(|role| [role.name, describe(role.context.as_ref())]),
        );
    }
    Ok(())
}

fn fail(console: &mut Console, error: impl Into<laravel::Error> + ToString) -> laravel::Result<()> {
    console.error(error.to_string());
    Err(error.into())
}
