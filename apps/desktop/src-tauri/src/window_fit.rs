//! Keeps the main window inside the screen's free area (the screen less the taskbar).
//!
//! The default window, 1280x800, is the whole of a 16:10 laptop screen at 150% scaling,
//! so with its title bar and borders it opens taller than the free area. Snapping such a
//! window to the top edge then left it "maximized" at the screen's full size: its borders
//! showed at the sides and its bottom sat under the taskbar. The maximize button was fine.

#[cfg(windows)]
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{PhysicalPosition, PhysicalSize, Runtime, WebviewWindow};

/// Before the window is first shown: shrink a window that does not fit the free area to
/// fit it, and centre it there.
pub fn fit_to_screen<R: Runtime>(w: &WebviewWindow<R>) {
    let monitor = match w.current_monitor() {
        Ok(Some(m)) => m,
        _ => match w.primary_monitor() {
            Ok(Some(m)) => m,
            _ => return,
        },
    };
    let (Ok(outer), Ok(inner)) = (w.outer_size(), w.inner_size()) else {
        return;
    };
    let work = *monitor.work_area();
    let Some(size) = fitted(outer, inner, work.size) else {
        return;
    };
    let frame = (
        outer.width.saturating_sub(inner.width),
        outer.height.saturating_sub(inner.height),
    );
    let _ = w.set_size(size);
    let centre = |free: u32, used: u32| (free.saturating_sub(used) / 2) as i32;
    let _ = w.set_position(PhysicalPosition::new(
        work.position.x + centre(work.size.width, size.width + frame.0),
        work.position.y + centre(work.size.height, size.height + frame.1),
    ));
}

/// The inner size that makes a window of `outer` size (inner size `inner`) fit `free`, or
/// `None` if it already fits.
fn fitted(
    outer: PhysicalSize<u32>,
    inner: PhysicalSize<u32>,
    free: PhysicalSize<u32>,
) -> Option<PhysicalSize<u32>> {
    if outer.width <= free.width && outer.height <= free.height {
        return None;
    }
    let frame_w = outer.width.saturating_sub(inner.width);
    let frame_h = outer.height.saturating_sub(inner.height);
    Some(PhysicalSize::new(
        inner.width.min(free.width.saturating_sub(frame_w)),
        inner.height.min(free.height.saturating_sub(frame_h)),
    ))
}

/// After a resize: a maximized window whose page does not start at the free area's left
/// edge, or runs below its bottom, was maximized at the wrong size. Restore it and maximize
/// it again, the way the maximize button does, which gets the size right.
#[cfg(windows)]
pub fn on_resized<R: Runtime>(w: &tauri::Window<R>) {
    // At most one repair every few seconds, so a repair that does not take never loops.
    static LAST_MS: AtomicU64 = AtomicU64::new(0);
    if !w.is_maximized().unwrap_or(false) {
        return;
    }
    let (Ok(Some(monitor)), Ok(pos), Ok(size)) =
        (w.current_monitor(), w.inner_position(), w.inner_size())
    else {
        return;
    };
    let work = monitor.work_area();
    if !misplaced(pos, size, work.position, work.size) {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if now.saturating_sub(LAST_MS.load(Ordering::Relaxed)) < 3000 {
        return;
    }
    LAST_MS.store(now, Ordering::Relaxed);
    let w = w.clone();
    std::thread::spawn(move || {
        let _ = w.unmaximize();
        std::thread::sleep(std::time::Duration::from_millis(60));
        let _ = w.maximize();
    });
}

/// Whether a maximized window's page (`pos`, `size`) sits outside the free area: off its
/// left edge (the window's border is showing) or past its bottom (under the taskbar).
#[cfg(any(windows, test))]
fn misplaced(
    pos: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    free_pos: PhysicalPosition<i32>,
    free: PhysicalSize<u32>,
) -> bool {
    const SLACK: i32 = 2;
    let bottom = pos.y + size.height as i32;
    let free_bottom = free_pos.y + free.height as i32;
    pos.x > free_pos.x + SLACK || bottom > free_bottom + SLACK
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(w: u32, h: u32) -> PhysicalSize<u32> {
        PhysicalSize::new(w, h)
    }

    #[test]
    fn a_window_bigger_than_the_free_area_is_shrunk_to_fit_it() {
        // 1280x800 at 150% on a 1920x1200 screen with a 72px taskbar.
        let fit = fitted(s(1942, 1256), s(1920, 1200), s(1920, 1128)).unwrap();
        assert_eq!(fit, s(1898, 1072));
        assert_eq!(fitted(s(1302, 856), s(1280, 800), s(2560, 1392)), None);
    }

    #[test]
    fn the_snapped_laptop_window_is_misplaced_and_a_proper_maximize_is_not() {
        let free = (PhysicalPosition::new(0, 0), s(1920, 1128));
        // Measured on the laptop after dragging the window to the top edge.
        assert!(misplaced(
            PhysicalPosition::new(11, 45),
            s(1898, 1144),
            free.0,
            free.1
        ));
        // What the maximize button gives: the page fills the free area below the title bar.
        assert!(!misplaced(
            PhysicalPosition::new(0, 34),
            s(1920, 1094),
            free.0,
            free.1
        ));
        // A taskbar on the left moves the free area; a proper maximize still starts at it.
        let left = (PhysicalPosition::new(72, 0), s(1848, 1200));
        assert!(!misplaced(
            PhysicalPosition::new(72, 34),
            s(1848, 1166),
            left.0,
            left.1
        ));
    }
}
