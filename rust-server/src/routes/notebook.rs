use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, patch, post, put};
use utoipa_axum::router::OpenApiRouter;

use crate::{
    controllers::{
        permissions::{api_get_notebook_capabilities, require_permission},
        websocket::{
            api_issue_ws_ticket, websocket_combined_handler, websocket_handler,
            websocket_presence_handler,
        },
    },
    domain::{
        activity::controller::{api_list_activity, api_record_edit},
        chat::controller::{
            api_delete_notebook_message, api_edit_notebook_message,
            api_list_notebook_message_versions, api_list_notebook_messages,
            api_send_notebook_message,
        },
        comments::controller::{
            api_create_thread, api_delete_comment, api_list_comments, api_reply, api_update_thread,
        },
        folder::controller::{
            api_create_folder, api_delete_folder, api_list_folders, api_move_notebook_to_folder,
            api_rename_folder, api_update_folder_tags,
        },
        grants::controller::{
            api_create_public_grant, api_delete_public_grant, api_list_public_grants,
        },
        notebook::controller::{
            api_clone_notebook, api_create_notebook, api_delete_notebook, api_get_notebooks,
            api_get_public_notebook_by_slug, api_get_public_notebooks, api_get_single_notebook,
            api_get_single_notebook_with_blocks, api_rename_notebook, api_save_notebook_content,
            api_search_notebooks, api_search_notebooks_ranked, api_update_notebook_tags,
            api_update_notebook_visibility,
        },
        push::controller::{api_subscribe_push, api_unsubscribe_push},
        snapshots::controller::{
            api_create_snapshot, api_delete_snapshot, api_list_snapshots, api_restore_snapshot,
        },
        user::controller::api_get_user_notebook_permissions,
    },
    models::state::AppState,
};

pub async fn notebook_routes(app_state: Arc<AppState>) -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::<Arc<AppState>>::new()
        .route("/create", post(api_create_notebook))
        .route("/folders", get(api_list_folders).post(api_create_folder))
        .route(
            "/folders/{folder_id}",
            patch(api_rename_folder).delete(api_delete_folder),
        )
        .route("/folders/{folder_id}/tags", patch(api_update_folder_tags))
        .route("/{id}/folder", patch(api_move_notebook_to_folder))
        .route(
            "/{id}/tags",
            patch(api_update_notebook_tags).route_layer(axum::middleware::from_fn_with_state(
                app_state.clone(),
                require_permission("notebook.tags.edit"),
            )),
        )
        .route(
            "/{id}/title",
            patch(api_rename_notebook).route_layer(axum::middleware::from_fn_with_state(
                app_state.clone(),
                require_permission("notebook.edit_name"),
            )),
        )
        .route(
            "/{id}",
            delete(api_delete_notebook).route_layer(axum::middleware::from_fn_with_state(
                app_state.clone(),
                require_permission("notebook.delete"),
            )),
        )
        .route(
            "/{id}",
            get(api_get_single_notebook).route_layer(axum::middleware::from_fn_with_state(
                app_state.clone(),
                require_permission("notebook.view"),
            )),
        )
        .route(
            "/{id}/full",
            get(api_get_single_notebook_with_blocks).route_layer(
                axum::middleware::from_fn_with_state(
                    app_state.clone(),
                    require_permission("notebook.view"),
                ),
            ),
        )
        .route(
            "/{id}/content",
            put(api_save_notebook_content)
                .route_layer(DefaultBodyLimit::max(crate::routes::BODY_LIMIT_CONTEUDO))
                .route_layer(axum::middleware::from_fn_with_state(
                    app_state.clone(),
                    require_permission("notebook.edit"),
                )),
        )
        .route("/{id}/clone", post(api_clone_notebook))
        .route(
            "/{id}/visibility",
            patch(api_update_notebook_visibility).route_layer(
                axum::middleware::from_fn_with_state(
                    app_state.clone(),
                    require_permission("notebook.manage_privacy"),
                ),
            ),
        )
        .route("/{id}/permissions", get(api_get_user_notebook_permissions))
        .route("/{id}/capabilities", get(api_get_notebook_capabilities))
        .route(
            "/{id}/public-grants",
            get(api_list_public_grants).post(api_create_public_grant),
        )
        .route(
            "/{id}/public-grants/{grant_id}",
            delete(api_delete_public_grant),
        )
        .route(
            "/{id}/chat/messages",
            get(api_list_notebook_messages).post(api_send_notebook_message),
        )
        .route(
            "/{id}/chat/messages/{message_id}",
            patch(api_edit_notebook_message).delete(api_delete_notebook_message),
        )
        .route(
            "/{id}/chat/messages/{message_id}/versions",
            get(api_list_notebook_message_versions),
        )
        .route(
            "/{id}/comments",
            get(api_list_comments).post(api_create_thread),
        )
        .route(
            "/{id}/comments/threads/{thread_id}/replies",
            post(api_reply),
        )
        .route(
            "/{id}/comments/threads/{thread_id}",
            patch(api_update_thread),
        )
        .route("/{id}/comments/{comment_id}", delete(api_delete_comment))
        .route(
            "/{id}/activity",
            get(api_list_activity).post(api_record_edit),
        )
        .route(
            "/{id}/snapshots",
            get(api_list_snapshots)
                .post(api_create_snapshot)
                .route_layer(DefaultBodyLimit::max(crate::routes::BODY_LIMIT_CONTEUDO)),
        )
        .route(
            "/{id}/snapshots/{snapshot_id}/restore",
            post(api_restore_snapshot),
        )
        .route("/{id}/snapshots/{snapshot_id}", delete(api_delete_snapshot))
        .route("/search/", get(api_search_notebooks))
        .route("/search/ranked/", get(api_search_notebooks_ranked))
        .route("/{id}/ws-ticket", post(api_issue_ws_ticket))
        .route("/ws/{notebook_id}", get(websocket_handler))
        .route("/ws/presence/{id}", get(websocket_presence_handler))
        // combined socket: sync + presence on a single connection
        .route(
            "/ws/combined/{notebook_id}",
            get(websocket_combined_handler),
        )
        .route("/all", get(api_get_notebooks))
        .route("/all/public", get(api_get_public_notebooks))
        .route("/public/{slug}", get(api_get_public_notebook_by_slug))
        .route(
            "/push/subscribe",
            post(api_subscribe_push).delete(api_unsubscribe_push),
        )
}
