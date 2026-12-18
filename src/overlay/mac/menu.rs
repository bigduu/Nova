//! The standalone CLI has no Nova.app service menu. Own one status item
//! alongside its event loop so a hidden window always has a way back.
use super::{tr, Panel};
use objc2::{define_class, msg_send, rc::Retained, sel, DefinedClass, MainThreadOnly};
use objc2_app_kit::{NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol, NSString};
use std::cell::Cell;

#[derive(Clone, Copy)]
enum Action {
    Toggle,
    Settings,
    Quit,
}

define_class!(
    // SAFETY: NSObject has no subclass requirements. The menu dispatches on
    // the process main thread; window changes happen after menu tracking ends.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<Option<Action>>]
    struct NovaLiveMenuTarget;

    unsafe impl NSObjectProtocol for NovaLiveMenuTarget {}

    impl NovaLiveMenuTarget {
        #[unsafe(method(toggleLive:))]
        fn toggle(&self, _sender: &NSMenuItem) {
            self.ivars().set(Some(Action::Toggle));
        }

        #[unsafe(method(modelSettings:))]
        fn settings(&self, _sender: &NSMenuItem) {
            self.ivars().set(Some(Action::Settings));
        }

        #[unsafe(method(quitLive:))]
        fn quit(&self, _sender: &NSMenuItem) {
            self.ivars().set(Some(Action::Quit));
        }
    }
);

pub(super) struct Menu {
    item: Retained<NSStatusItem>,
    toggle: Retained<NSMenuItem>,
    target: Retained<NovaLiveMenuTarget>,
    visible: bool,
}

impl Menu {
    pub(super) fn new(mtm: MainThreadMarker) -> Self {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            button.setTitle(&NSString::from_str("✦ Nova Live"));
        }
        let allocated = NovaLiveMenuTarget::alloc(mtm).set_ivars(Cell::new(None));
        // SAFETY: use NSObject's designated initializer with initialized ivars.
        let target: Retained<NovaLiveMenuTarget> = unsafe { msg_send![super(allocated), init] };
        let menu = NSMenu::new(mtm);
        let row = |title: &str, action| {
            let row = NSMenuItem::new(mtm);
            row.setTitle(&NSString::from_str(title));
            // SAFETY: both selectors take exactly one NSMenuItem argument;
            // the target remains alive until the menu is detached.
            unsafe {
                row.setTarget(Some(&target));
                row.setAction(Some(action));
            }
            menu.addItem(&row);
            row
        };
        let toggle = row(tr("Hide Nova Live", "隐藏 Nova Live"), sel!(toggleLive:));
        row(
            tr("Models & Connections…", "模型与连接…"),
            sel!(modelSettings:),
        );
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        row(tr("Quit Nova Live", "退出 Nova Live"), sel!(quitLive:));
        item.setMenu(Some(&menu));
        Self {
            item,
            toggle,
            target,
            visible: true,
        }
    }

    pub(super) fn tick(&mut self, panel: &Panel) -> bool {
        match self.target.ivars().take() {
            Some(Action::Quit) => return false,
            Some(Action::Settings) => panel.settings(),
            Some(Action::Toggle) => {
                self.visible = !self.visible;
                let title = if self.visible {
                    panel.window.orderFrontRegardless();
                    tr("Hide Nova Live", "隐藏 Nova Live")
                } else {
                    panel.hide();
                    tr("Show Nova Live", "显示 Nova Live")
                };
                self.toggle.setTitle(&NSString::from_str(title));
            }
            None => {}
        }
        !self.visible || panel.tick()
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        self.item.setMenu(None);
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}
