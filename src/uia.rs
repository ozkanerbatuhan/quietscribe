//! Thin wrapper over Windows UI Automation (the accessibility tree).
//!
//! Native FindFirst / FindAll with property conditions is fast; walking the
//! tree element by element through a WebView2 app is not.

use windows::core::{Interface, BSTR, VARIANT};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{SetCursorPos, SetForegroundWindow};

pub const GROUP: i32 = UIA_GroupControlTypeId.0;
pub const TEXT: i32 = UIA_TextControlTypeId.0;
pub const BUTTON: i32 = UIA_ButtonControlTypeId.0;
pub const MENU_ITEM: i32 = UIA_MenuItemControlTypeId.0;
pub const RADIO: i32 = UIA_RadioButtonControlTypeId.0;
pub const EDIT: i32 = UIA_EditControlTypeId.0;

pub struct Uia {
    pub auto: IUIAutomation,
}

#[derive(Clone)]
pub struct Elem {
    pub el: IUIAutomationElement,
}

impl Uia {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let auto: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            Ok(Self { auto })
        }
    }

    pub fn from_hwnd(&self, hwnd: HWND) -> Option<Elem> {
        unsafe { self.auto.ElementFromHandle(hwnd).ok().map(|el| Elem { el }) }
    }

    fn id_cond(&self, id: &str) -> Option<IUIAutomationCondition> {
        unsafe {
            self.auto
                .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(id)))
                .ok()
        }
    }

    fn type_cond(&self, control_type: i32) -> Option<IUIAutomationCondition> {
        unsafe {
            self.auto
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(control_type))
                .ok()
        }
    }

    /// First descendant with this AutomationId.
    pub fn find_id(&self, root: &Elem, id: &str) -> Option<Elem> {
        let cond = self.id_cond(id)?;
        unsafe {
            root.el
                .FindFirst(TreeScope_Descendants, &cond)
                .ok()
                .map(|el| Elem { el })
        }
    }

    fn collect(&self, root: &Elem, scope: TreeScope, control_type: i32) -> Vec<Elem> {
        let Some(cond) = self.type_cond(control_type) else {
            return vec![];
        };
        let mut out = vec![];
        unsafe {
            if let Ok(arr) = root.el.FindAll(scope, &cond) {
                let n = arr.Length().unwrap_or(0);
                for i in 0..n {
                    if let Ok(el) = arr.GetElement(i) {
                        out.push(Elem { el });
                    }
                }
            }
        }
        out
    }

    /// All descendants of one control type, in tree order.
    pub fn find_all(&self, root: &Elem, control_type: i32) -> Vec<Elem> {
        self.collect(root, TreeScope_Descendants, control_type)
    }

    pub fn children(&self, root: &Elem, control_type: i32) -> Vec<Elem> {
        self.collect(root, TreeScope_Children, control_type)
    }

    pub fn parent(&self, e: &Elem) -> Option<Elem> {
        unsafe {
            let walker = self.auto.ControlViewWalker().ok()?;
            walker.GetParentElement(&e.el).ok().map(|el| Elem { el })
        }
    }

    /// First descendant of `control_type` whose name is one of `names`.
    pub fn find_named(&self, root: &Elem, control_type: i32, names: &[&str]) -> Option<Elem> {
        self.find_all(root, control_type)
            .into_iter()
            .find(|e| names.contains(&e.name().as_str()))
    }
}

impl Elem {
    pub fn name(&self) -> String {
        unsafe {
            self.el
                .CurrentName()
                .map(|s| s.to_string())
                .unwrap_or_default()
        }
    }

    pub fn automation_id(&self) -> String {
        unsafe {
            self.el
                .CurrentAutomationId()
                .map(|s| s.to_string())
                .unwrap_or_default()
        }
    }

    pub fn alive(&self) -> bool {
        unsafe { self.el.CurrentProcessId().is_ok() }
    }

    fn pattern<T: Interface>(&self, id: UIA_PATTERN_ID) -> Option<T> {
        unsafe { self.el.GetCurrentPatternAs::<T>(id).ok() }
    }

    pub fn invoke(&self) -> bool {
        self.pattern::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            .map(|p| unsafe { p.Invoke().is_ok() })
            .unwrap_or(false)
    }

    pub fn toggle(&self) -> bool {
        self.pattern::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            .map(|p| unsafe { p.Toggle().is_ok() })
            .unwrap_or(false)
    }

    /// Some(true) when a toggle button is on; None without a toggle pattern.
    pub fn is_on(&self) -> Option<bool> {
        self.pattern::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            .and_then(|p| unsafe { p.CurrentToggleState().ok() })
            .map(|s| s == ToggleState_On)
    }

    pub fn select(&self) -> bool {
        self.pattern::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            .map(|p| unsafe { p.Select().is_ok() })
            .unwrap_or(false)
    }

    pub fn scroll_into_view(&self) {
        if let Some(p) = self.pattern::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId) {
            unsafe {
                let _ = p.ScrollIntoView();
            }
        }
    }

    pub fn value(&self) -> String {
        self.pattern::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .and_then(|p| unsafe { p.CurrentValue().ok() })
            .map(|s| s.to_string())
            .unwrap_or_else(|| self.name())
    }

    pub fn set_focus(&self) -> bool {
        unsafe { self.el.SetFocus().is_ok() }
    }

    pub fn has_focus(&self) -> bool {
        unsafe {
            self.el
                .CurrentHasKeyboardFocus()
                .map(|b| b.as_bool())
                .unwrap_or(false)
        }
    }

    /// A real mouse click in the middle of the element.
    pub fn click(&self) -> bool {
        unsafe {
            let Ok(r) = self.el.CurrentBoundingRectangle() else {
                return false;
            };
            if r.right <= r.left || r.bottom <= r.top {
                return false;
            }
            if let Ok(h) = self.el.CurrentNativeWindowHandle() {
                if !h.is_invalid() {
                    let _ = SetForegroundWindow(h);
                }
            }
            let _ = SetCursorPos((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            let mk = |flags| INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            };
            SendInput(
                &[mk(MOUSEEVENTF_LEFTDOWN), mk(MOUSEEVENTF_LEFTUP)],
                std::mem::size_of::<INPUT>() as i32,
            );
            true
        }
    }

    /// Invoke, else toggle, else a real click.
    pub fn press(&self) -> bool {
        self.invoke() || self.toggle() || self.click()
    }
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    }
}

/// Taps a key, optionally with Ctrl held.
pub fn tap(vk: VIRTUAL_KEY, ctrl: bool) {
    let mut seq = vec![];
    if ctrl {
        seq.push(key(VK_CONTROL, false));
    }
    seq.push(key(vk, false));
    seq.push(key(vk, true));
    if ctrl {
        seq.push(key(VK_CONTROL, true));
    }
    unsafe {
        SendInput(&seq, std::mem::size_of::<INPUT>() as i32);
    }
    std::thread::sleep(std::time::Duration::from_millis(60));
}

pub fn escape(times: usize) {
    for _ in 0..times {
        tap(VK_ESCAPE, false);
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
}
