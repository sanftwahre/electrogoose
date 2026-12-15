//! Temporary navigation is retained only after the destination accepts a transfer.
use super::*;
use crate::{address_bar::Address, remote_ui::RemoteFileDrag};
use electro_goose::remote_workspace::EntryKind;
use gpui::{Div, DragMoveEvent, Stateful};

pub(crate) fn local_spring_target(
    el: Stateful<Div>,
    id: TabId,
    path: PathBuf,
    cx: &mut Context<ExplorerShell>,
) -> Stateful<Div> {
    let destination = Address::Local(path.clone());
    let remote_target = destination.clone();
    el.on_drag_move::<FileDrag>(
        cx.listener(move |this, e: &DragMoveEvent<FileDrag>, _, cx| {
            if e.bounds.contains(&e.event.position)
                && e.drag(cx)
                    .sources
                    .iter()
                    .any(|source| path.starts_with(source))
            {
                return;
            }
            this.spring_hover(id, &destination, e, cx);
        }),
    )
    .on_drag_move::<RemoteFileDrag>(cx.listener(move |this, e, _, cx| {
        this.spring_hover(id, &remote_target, e, cx);
    }))
}

impl ExplorerShell {
    pub(crate) fn spring_hover<T>(
        &mut self,
        id: TabId,
        target: &Address,
        event: &DragMoveEvent<T>,
        cx: &mut Context<Self>,
    ) {
        let same = self
            .ux
            .spring
            .as_ref()
            .is_some_and(|(tab, p, _)| *tab == id && p == target);
        if !event.bounds.contains(&event.event.position) {
            if same {
                self.ux.spring = None;
            }
            return;
        }
        if same {
            return;
        }
        let destination = target.clone();
        let timer = cx.background_executor().timer(Duration::from_millis(750));
        let task = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                if !cx.has_active_drag() {
                    return;
                }
                // The listing may have changed during the hover delay.
                let origin = match &destination {
                    Address::Local(path) => {
                        let Some(tab) = this.tabs.get(id) else { return };
                        let state = &tab.explorer;
                        if !matches!(state.listing, Listing::Ready { .. })
                            || &state.path == path
                            || !(state.path.starts_with(path)
                                || state.visible_entries().any(|e| e.is_dir && &e.path == path))
                        {
                            return;
                        }
                        Address::Local(state.path.clone())
                    }
                    Address::Remote(path) => {
                        let Some(state) = this.remote.state(id) else {
                            return;
                        };
                        if !matches!(state.listing, RemoteListing::Ready(_))
                            || &state.path == path
                            || !(state.path.starts_with(path)
                                || state
                                    .visible_entries()
                                    .any(|e| e.kind == EntryKind::Directory && &e.path == path))
                        {
                            return;
                        }
                        Address::Remote(state.path.clone())
                    }
                };
                this.ux.spring_origin.get_or_insert((id, origin));
                this.visit_spring(id, destination, cx);
            });
        });
        self.ux.spring = Some((id, target.clone(), task));
    }

    fn visit_spring(&mut self, id: TabId, path: Address, cx: &mut Context<Self>) {
        match path {
            Address::Local(path) => self.navigate(id, path, cx),
            Address::Remote(path) => self.load_remote(id, Some(path), cx),
        }
    }

    pub(crate) fn spring_leave<T>(
        &mut self,
        id: TabId,
        event: &DragMoveEvent<T>,
        cx: &mut Context<Self>,
    ) {
        if !event.bounds.contains(&event.event.position)
            && self
                .ux
                .spring_origin
                .as_ref()
                .is_some_and(|(tab, _)| *tab == id)
        {
            self.cancel_spring(cx);
        }
    }

    pub(crate) fn accept_spring(&mut self, id: TabId) {
        if self
            .ux
            .spring_origin
            .as_ref()
            .is_some_and(|(tab, _)| *tab == id)
        {
            self.ux.spring_origin = None;
        }
    }

    pub(crate) fn cancel_spring(&mut self, cx: &mut Context<Self>) {
        self.ux.spring = None;
        if let Some((id, path)) = self.ux.spring_origin.take() {
            self.visit_spring(id, path, cx);
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::file_interaction_tests::{open_workspaces, wait_for};
    use gpui::{Modifiers, TestAppContext};
    use std::fs;

    #[gpui::test]
    fn accepted_spring_copy_keeps_the_destination_open(cx: &mut TestAppContext) {
        let runtime = build_runtime().unwrap();
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(root.path().join("one"), "contents").unwrap();
        let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
        let source = cx.debug_bounds("entry-target-1-1").unwrap().center();
        let target = cx.debug_bounds("entry-target-1-0").unwrap().center();
        let copy = Modifiers {
            alt: true,
            ..Modifiers::none()
        };
        cx.simulate_mouse_down(source, MouseButton::Left, copy);
        cx.simulate_mouse_move(source + point(px(9.), px(0.)), MouseButton::Left, copy);
        cx.simulate_mouse_move(target, MouseButton::Left, copy);
        cx.executor().advance_clock(Duration::from_millis(800));
        wait_for(cx, &view, |s| {
            let explorer = &s.tabs.get(id).unwrap().explorer;
            explorer.path == folder && matches!(explorer.listing, Listing::Ready { .. })
        });
        let body = cx.debug_bounds("files-1").unwrap().center();
        cx.simulate_mouse_move(body, MouseButton::Left, copy);
        cx.simulate_mouse_up(body, MouseButton::Left, copy);
        wait_for(cx, &view, |s| {
            let explorer = &s.tabs.get(id).unwrap().explorer;
            explorer.path == folder && explorer.visible_entries().any(|entry| entry.name == "one")
        });
        assert_eq!(fs::read(folder.join("one")).unwrap(), b"contents");
        assert_eq!(fs::read(root.path().join("one")).unwrap(), b"contents");
    }

    #[gpui::test]
    fn narrow_breadcrumbs_keep_parent_visible_and_expand_on_demand(cx: &mut TestAppContext) {
        let runtime = build_runtime().unwrap();
        let root = tempfile::tempdir().unwrap();
        let sub = root.path().join("one/two/three/four");
        fs::create_dir_all(&sub).unwrap();
        let (view, cx, _, _) = open_workspaces(cx, &runtime, &sub, &sub, false);
        cx.simulate_resize(size(px(490.), px(500.)));
        cx.run_until_parked();
        let button = cx.debug_bounds("show-ancestors-1").unwrap();
        let parent: &'static str = format!("breadcrumb-1-{}", sub.components().count() - 2).leak();
        let collapsed = cx.debug_bounds(parent).unwrap();
        let trail = cx.debug_bounds("breadcrumbs-1").unwrap();
        assert!(collapsed.left() > button.right() && collapsed.right() < trail.right());
        cx.simulate_click(button.center(), Modifiers::none());
        cx.run_until_parked();
        let expanded = cx.debug_bounds(parent).unwrap();
        assert!(expanded.left() > collapsed.left());
        let ancestor = format!("breadcrumb-1-{}", root.path().components().count() - 1).leak();
        let target = cx.debug_bounds(ancestor).unwrap().center();
        assert!(trail.contains(&target));
        cx.simulate_click(target, Modifiers::none());
        wait_for(cx, &view, |s| {
            s.tabs.active().unwrap().explorer.path == root.path()
        });
        cx.cx.read(|cx| assert!(view.read(cx).address.is_none()));
    }
}
