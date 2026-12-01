//! laravel-rust has no `Gate::before`, so PBAC reaches policies by being called from them.

use laravel::Application;
use laravel::auth::{Access, Authorizable, policy};
use laravel::config::Env;
use laravel::config::database::ConnectionConfig;
use laravel::db::DatabaseManager;
use laravel::model::model;
use laravel_pbac::{HasRoles, Pbac, PbacServiceProvider, Role, Target};

#[model]
pub struct User {
    pub id: i64,
    pub name: String,
}

impl Authorizable for User {}

#[model]
pub struct Post {
    pub id: i64,
    pub user_id: i64,
}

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

fn application() -> Application {
    let mut connection = ConnectionConfig::new("sqlite::memory:");
    connection.max_connections = 1;
    connection.idle_timeout = None;
    connection.max_lifetime = None;
    Application::configure()
        .replace_env(Env::from_iter([("APP_ENV", "testing")]))
        .with_providers(|providers| {
            providers.add(PbacServiceProvider);
        })
        .with_config(move |config, _| {
            config.database.default = "primary".into();
            config.database.add_connection("primary", connection);
        })
        .refresh_database()
        .create()
}

#[tokio::test]
async fn a_policy_defers_to_pbac_for_the_abilities_it_manages() -> laravel::Result<()> {
    let app = application();
    app.scope(async || {
        let db = app
            .resolve::<DatabaseManager>()
            .await
            .default_connection()?;
        db.query("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)")
            .statement()
            .await?;
        db.query("CREATE TABLE posts (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL)")
            .statement()
            .await?;
        let author = User::create().name("Author".to_owned()).await?;
        let editor = User::create().name("Editor".to_owned()).await?;
        let post = Post::create().user_id(author.id).await?;

        // Not managed yet: the policy's own ownership rule decides.
        assert!(author.can(PostPolicy::update, &post).await?);
        assert!(!editor.can(PostPolicy::update, &post).await?);

        // Once a permission row exists, PBAC decides, and ownership alone no longer counts.
        let role = Role::find_or_create("editor", None).await?;
        role.give_permission_to("posts.update", None).await?;
        editor.assign_role(&role).await?;
        assert!(editor.can(PostPolicy::update, &post).await?);
        assert!(!author.can(PostPolicy::update, &post).await?);
        Ok(())
    })
    .await
}
