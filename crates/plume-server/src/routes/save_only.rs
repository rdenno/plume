//! Save-only games: a game installed some other way (a Steam copy, say) whose saves Plume
//! keeps. It is a normal game record with no library folder and no files, so the save,
//! play time and metadata routes work for it as for any game.
//!
//! Its id comes from the title like a library folder's (`Hades II` -> `hades-ii`). A library
//! folder that later gets the same id takes the record over (see [`crate::scan`]): the game
//! becomes installable and keeps its save history. Adding one for a game that is already in
//! the library (same id, or a library game that stands for the same title or store ids) is
//! refused: that game's saves sync already.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use plume_core::api::{GameInfo, NewSaveOnlyGame};
use plume_core::meta::GameMeta;

use crate::error::{AppError, AppResult};
use crate::library_match::{LibraryIndex, Want};
use crate::unpack::slug::slug_from_stem;
use crate::{db, gameinfo, AppState};

const MAX_TITLE: usize = 200;

/// `POST /save-only-games`: 201 with the new game.
pub async fn create(
    State(state): State<AppState>,
    Json(req): Json<NewSaveOnlyGame>,
) -> AppResult<(StatusCode, Json<GameInfo>)> {
    let title = req.title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() || title.len() > MAX_TITLE {
        return Err(AppError::bad_request(format!(
            "a title of 1 to {MAX_TITLE} characters is required"
        )));
    }
    let id = slug_from_stem(&title).ok_or_else(|| {
        AppError::bad_request(format!("cannot derive a game id from the title {title:?}"))
    })?;
    if let Some(g) = db::get_game(state.db(), &id).await? {
        return Err(AppError::InvalidState(if g.save_only {
            format!("{} is already a save-only game ({id})", g.title)
        } else {
            format!(
                "{} is in the library already ({id}); its saves sync with it",
                g.title
            )
        }));
    }
    let library = LibraryIndex::load(state.db(), state.enrichment_active()).await?;
    let want = Want {
        gog: None,
        steam: req.steam_appid,
        igdb: req.igdb_id,
        title: &title,
    };
    if let Some(other) = library.find(&want, false) {
        return Err(AppError::InvalidState(format!(
            "{title} is in the library already ({other}); its saves sync with it"
        )));
    }
    let meta = GameMeta {
        title: Some(title.clone()),
        steam_appid: req.steam_appid,
        igdb_id: req.igdb_id,
        ..Default::default()
    };
    let now = chrono::Utc::now().timestamp();
    if !db::insert_save_only_game(state.db(), &id, &title, &meta, now).await? {
        return Err(AppError::InvalidState(format!(
            "the id {id} was just taken"
        )));
    }
    tracing::info!(game = %id, %title, "save-only game added");
    // Save paths come from the Ludusavi match like any game's; better metadata may refine it.
    if let Err(e) = state.rematch_save_paths_for(&id).await {
        tracing::warn!(game = %id, error = %format!("{e:#}"), "matching save paths failed");
    }
    state.enqueue_metadata(&id);
    state.sizes().wake();
    let info = gameinfo::get(&state, &id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("game {id} not found")))?;
    Ok((StatusCode::CREATED, Json(info)))
}

/// `DELETE /save-only-games/{id}` (and `DELETE /games/{id}` for one): forget a save-only
/// game. Its save history stays on the server: adding the same title again brings it back.
pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    remove(&state, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn remove(state: &AppState, id: &str) -> AppResult<()> {
    let g = db::get_game(state.db(), id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("game {id} not found")))?;
    if !g.save_only {
        return Err(AppError::InvalidState(format!(
            "{} is a library game, not a save-only game",
            g.title
        )));
    }
    db::delete_game_records(state.db(), id).await?;
    let _ = tokio::fs::remove_dir_all(state.config().art_dir().join(id)).await;
    tracing::info!(game = %id, "save-only game removed");
    Ok(())
}
