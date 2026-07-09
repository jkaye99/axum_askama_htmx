mod entity;
use std::{borrow::Cow, sync::Arc};

use askama::Template;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{delete, get},
    Form, Router, ServiceExt,
};
use axum_messages::{Message, Messages, MessagesManagerLayer};
use migration::{Migrator, MigratorTrait};
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::{NotSet, Set},
    Order, QueryOrder,
};
use sea_orm::{Database, DatabaseConnection, EntityTrait};
use serde::{Deserialize, Serialize};
use tower_http::trace::TraceLayer;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use tokio::net::TcpListener;

use entity::person;
use entity::prelude::*;

use validator::{Validate, ValidationError};

use tower_sessions::{MemoryStore, SessionManagerLayer};

#[derive(Clone)]
struct AppState {
    db: DatabaseConnection,
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                format!(
                    "{}=debug,tower_http=debug,axum::rejection=trace",
                    env!("CARGO_CRATE_NAME")
                )
                .into()
            }),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let database_url = std::env::var("DATABASE_URL").unwrap();
    let db = Database::connect(database_url).await.unwrap();
    let state = Arc::new(AppState { db });

    Migrator::up(&state.db, None).await.unwrap();

    let session_store = MemoryStore::default();
    let session_layer = SessionManagerLayer::new(session_store).with_secure(false);

    let app = Router::new()
        .route("/", get(hello))
        .route("/login", get(login_form))
        .route("/users", get(get_users).post(create_user))
        .route("/users/{id}", get(get_user))
        .route("/users/{id}/edit", get(edit_user).put(update_user))
        .route("/users/{id}/delete", delete(delete_user))
        .layer(MessagesManagerLayer)
        .layer(session_layer)
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    let listener = TcpListener::bind("0.0.0.0:3000").await.unwrap();
    tracing::debug!("listening on {}", listener.local_addr().unwrap());

    axum::serve(listener, app).await.unwrap();
}

async fn hello() -> String {
    String::from("Hello")
}

struct HtmlTemplate<T>(T);

impl<T> IntoResponse for HtmlTemplate<T>
where
    T: Template,
{
    fn into_response(self) -> Response {
        match self.0.render() {
            Ok(html) => Html(html).into_response(),
            Err(err) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to render template. Error: {err}"),
            )
                .into_response(),
        }
    }
}

#[derive(Template)]
#[template(path = "hello.jinja.html")]
struct HelloTemplate {
    people: Vec<person::Model>,
    messages: Vec<Message>,
}

#[derive(Template)]
#[template(path = "edit.jinja.html")]
struct EditPerson {
    person: person::Model,
}

#[derive(Template)]
#[template(path = "row.jinja.html")]
struct ViewPerson {
    person: person::Model,
}

#[derive(Template, Deserialize, Debug)]
#[template(path = "login.jinja.html")]
struct LoginForm {
    username: Option<String>,
    password: Option<String>,
}

async fn login_form() -> impl IntoResponse {
    let template = LoginForm {
        username: None,
        password: None,
    };

    Html(template.render().unwrap())
}

async fn get_user(Path(path): Path<i32>, State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let person = Person::find_by_id(path).one(&state.db).await.unwrap();
    let template = ViewPerson {
        person: person.unwrap(),
    };

    HtmlTemplate(template)
}

async fn get_users(messages: Messages, State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let m = messages
        .into_iter()
        // .map(|message| message)
        .collect::<Vec<_>>();

    let people = Person::find()
        .order_by(person::Column::Id, Order::Asc)
        .all(&state.db)
        .await
        .unwrap();

    let template = HelloTemplate {
        people,
        messages: m,
    };

    HtmlTemplate(template)
}

#[derive(Debug, Deserialize, Serialize, Validate)]
struct NewUser {
    #[validate(required, custom(function = "validate_username"))]
    username: Option<String>,
}

fn validate_username(username: &str) -> Result<(), ValidationError> {
    if username.is_empty() {
        return Err(ValidationError::new("empty_username")
            .with_message(Cow::from("Username can not be empty")));
    }

    Ok(())
}

async fn create_user(
    messages: Messages,
    State(state): State<Arc<AppState>>,
    Form(form): Form<NewUser>,
) -> impl IntoResponse {
    match form.validate() {
        Ok(_) => {
            let user = person::ActiveModel {
                id: NotSet,
                username: Set(form.username.unwrap().to_lowercase()),
                created_at: Set(chrono::Utc::now().fixed_offset()),
                ..Default::default()
            };

            if let Err(e) = Person::insert(user).exec(&state.db).await {
                messages.error("Username already taken. Please choose another.");
                println!("{}", e);
            };
        }
        Err(e) => {
            println!("{}", e);
        }
    }

    Redirect::to("/users")
}

async fn edit_user(Path(path): Path<i32>, State(state): State<Arc<AppState>>) -> impl IntoResponse {
    dbg!(&path);
    let person = Person::find_by_id(path).one(&state.db).await.unwrap();
    let template = EditPerson {
        person: person.unwrap(),
    };

    HtmlTemplate(template)
}

async fn update_user(
    Path(path): Path<i32>,
    State(state): State<Arc<AppState>>,
    Form(form): Form<NewUser>,
) -> impl IntoResponse {
    let person = Person::find_by_id(path).one(&state.db).await.unwrap();
    let mut person: person::ActiveModel = person.clone().unwrap().into();
    person.username = Set(form.username.unwrap().to_lowercase());
    person.updated_at = Set(Some(chrono::Utc::now().fixed_offset()));

    let person = person.update(&state.db).await.unwrap();

    let template = ViewPerson { person };

    HtmlTemplate(template)
}

async fn delete_user(Path(path): Path<i32>, State(state): State<Arc<AppState>>) {
    Person::delete_by_id(path).exec(&state.db).await.unwrap();
}
