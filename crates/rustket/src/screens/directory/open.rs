//! Opening a room found outside the sidebar (directory, quick switcher, new
//! rooms): the rules and requests are the core's ([`rustket_core::open`]);
//! this is the glue that opens the room in the app.

use crate::i18n::t;
use iced::Task;
use rustket_core::Workspace;
use rustket_core::moderation::direct_with;
pub use rustket_core::open::{Direct, Opened, Target, apply, local, local_dm, resolve};

use crate::component::{Action, Ctx, Effect};
use crate::error::Res;
use crate::room::UpdateCtx;

/// The direct message with the person `uid` that opens without a request. By
/// the ids: a name may be another person's by now.
pub fn direct_here(ws: &Workspace, uid: &str) -> Option<String> {
    local(ws, &Target::Room(direct_with(ws, uid)?))
}

/// Asks the server for the direct message with the person `uid`
/// ([`rustket_core::open::direct`]).
pub fn direct<M: Send + 'static>(
    ctx: &UpdateCtx<'_>,
    uid: &str,
    map: impl FnOnce(Res<Direct>) -> M + Send + 'static,
) -> Task<M> {
    let me = ctx.workspace.user_id().unwrap_or_default().to_owned();
    let (uid, known) = (uid.to_owned(), direct_with(ctx.workspace, uid));
    ctx.rest_task(
        move |rest| rustket_core::open::direct(rest, me, uid, known),
        map,
    )
}

/// The room of [`direct`], put into the workspace, or why there is none.
pub fn direct_room(ws: &mut Workspace, d: Direct) -> std::result::Result<String, String> {
    match d {
        Direct::Room(o) => Ok(apply(ws, *o)),
        Direct::NoAccount => Err(t!("room_panel.dm_no_account").into_owned()),
        Direct::NotTheirs => Err(t!("room_panel.dm_not_theirs").into_owned()),
    }
}

/// Opens `target`: right away when the workspace has it, else after fetching
/// it (`map` wraps the result; feed it back to [`finish`]).
pub fn open<M: Send + 'static>(
    ctx: &Ctx<'_>,
    target: Target,
    map: impl FnOnce(Res<Opened>) -> M + Send + 'static,
) -> Action<M> {
    if let Some(rid) = local(ctx.workspace, &target) {
        return Action::effect(Effect::OpenRoom(rid));
    }
    Action::task(ctx.rest_task(move |rest| resolve(rest, target), map))
}

/// Applies a fetched room and asks the app to open it.
pub fn finish<M>(ws: &mut Workspace, r: Res<Opened>) -> std::result::Result<Action<M>, String> {
    match r {
        Ok(o) => {
            let rid = apply(ws, o);
            Ok(Action::effect(Effect::OpenRoom(rid)))
        }
        Err(e) => Err(e.user_text()),
    }
}
