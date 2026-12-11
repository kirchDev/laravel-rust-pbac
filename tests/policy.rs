//! Laravel for Rust has no global gate, so PBAC reaches policies by being called from them.

mod common;

use common::{Post, User, fixtures};
use laravel::auth::{Access, Authorizable, policy};
use laravel::testing::prelude::*;
use laravel_pbac::{HasRoles, Pbac, Place, Role, Target};

impl Authorizable for User {}

struct PostPolicy;

#[policy]
impl PostPolicy {
    /// PBAC decides when it manages the ability; otherwise the policy's own rule does.
    async fn update(user: &User, post: &Post) -> laravel::Result<Access> {
        let pbac = laravel::resolve::<Pbac>().await?;
        Ok(
            match pbac
                .access(user, "posts.update", Some(Target::of(post)))
                .await?
            {
                Some(access) => access,
                None if user.id == post.user_id => Access::allow(),
                None => Access::deny("You do not own this post."),
            },
        )
    }
}

#[laravel::test(app = common::create)]
async fn a_policy_defers_to_pbac_for_the_abilities_it_manages(
    _app: Application,
) -> laravel::Result<()> {
    let (author, editor, post, _) = fixtures().await?;

    // Not managed yet: the policy's own ownership rule decides.
    assert!(author.can(PostPolicy::update, &post).await?);
    assert!(!editor.can(PostPolicy::update, &post).await?);

    // Once a permission row exists, PBAC decides, and ownership alone no longer counts.
    let role = Role::find_or_create("editor", Place::Global).await?;
    role.give_permission_to("posts.update", None).await?;
    editor.assign_role(&role, Place::Global).await?;
    assert!(editor.can(PostPolicy::update, &post).await?);
    assert!(!author.can(PostPolicy::update, &post).await?);
    Ok(())
}
