/*
  The parts of SDL that z3d's controller-only build leaves out (windows, file system, trays,
  message boxes, ...), as SDL's other code reaches for them: each does nothing and says
  there's nothing (no windows, no program name). Keeps SDL's own source unchanged.
*/

#include "SDL_internal.h"
#include "video/SDL_sysvideo.h"
#include "video/SDL_clipboard_c.h"
#include "tray/SDL_tray_utils.h"
#include "time/SDL_time_c.h"

void SDL_CleanupTrays(void) {}
void SDL_QuitAsyncIO(void) {}
void SDL_QuitCPUInfo(void) {}
void SDL_QuitPixelFormatDetails(void) {}

SDL_VideoDevice *SDL_GetVideoDevice(void) { return NULL; }
bool SDL_HasWindows(void) { return false; }
SDL_Window *SDL_GetToplevelForKeyboardFocus(void) { return NULL; }
void SDL_ToggleDragAndDropSupport(void) {}
bool SDL_MinimizeWindow(SDL_Window *window) { (void)window; return SDL_Unsupported(); }
bool SDL_RestoreWindow(SDL_Window *window) { (void)window; return SDL_Unsupported(); }
bool SDL_TextInputActive(SDL_Window *window) { (void)window; return false; }
bool SDL_ShowMessageBox(const SDL_MessageBoxData *data, int *button) { (void)data; (void)button; return SDL_Unsupported(); }
int SDL_GetMessageBoxCount(void) { return 0; }
bool SDL_HasActiveTrays(void) { return false; }
void SDL_UpdateTrays(void) {}

/* Displays: none (a gamepad's gyro then isn't turned to match the screen's orientation). */
SDL_DisplayID SDL_GetPrimaryDisplay(void) { return 0; }
SDL_DisplayOrientation SDL_GetNaturalDisplayOrientation(SDL_DisplayID id) { (void)id; return SDL_ORIENTATION_UNKNOWN; }
void SDL_OnDisplayAdded(SDL_VideoDisplay *display) { (void)display; }
void SDL_OnDisplayMoved(SDL_VideoDisplay *display) { (void)display; }

/* Windows: none (so this is the video thread, as far as anything asks). */
bool SDL_OnVideoThread(void) { return true; }
SDL_SystemTheme SDL_GetSystemTheme(void) { return SDL_SYSTEM_THEME_UNKNOWN; }
void SDL_GetSystemTimeLocalePreferences(SDL_DateFormat *df, SDL_TimeFormat *tf) { (void)df; (void)tf; }

SDL_Window *SDL_GetWindowFromID(SDL_WindowID id) { (void)id; return NULL; }
SDL_WindowID SDL_GetWindowID(SDL_Window *window) { (void)window; return 0; }
const SDL_Rect *SDL_GetWindowMouseRect(SDL_Window *window) { (void)window; return NULL; }
void SDL_OnWindowDisplayChanged(SDL_Window *window) { (void)window; }
void SDL_OnWindowEnter(SDL_Window *window) { (void)window; }
void SDL_OnWindowFocusGained(SDL_Window *window) { (void)window; }
void SDL_OnWindowFocusLost(SDL_Window *window) { (void)window; }
void SDL_OnWindowHidden(SDL_Window *window) { (void)window; }
void SDL_OnWindowLeave(SDL_Window *window) { (void)window; }
void SDL_OnWindowMaximized(SDL_Window *window) { (void)window; }
void SDL_OnWindowMinimized(SDL_Window *window) { (void)window; }
void SDL_OnWindowMoved(SDL_Window *window) { (void)window; }
void SDL_OnWindowPixelSizeChanged(SDL_Window *window) { (void)window; }
void SDL_OnWindowResized(SDL_Window *window) { (void)window; }
void SDL_OnWindowRestored(SDL_Window *window) { (void)window; }
void SDL_OnWindowShown(SDL_Window *window) { (void)window; }
void SDL_CheckWindowPixelSizeChanged(SDL_Window *window) { (void)window; }
void SDL_UpdateWindowGrab(SDL_Window *window) { (void)window; }

/* Clipboard and pictures (cursors, icons): none. */
void SDL_CancelClipboardData(Uint32 sequence) { (void)sequence; }
bool SDL_SaveClipboardMimeTypes(const char *const *types, size_t count) { (void)types; (void)count; return false; }
SDL_Surface *SDL_CreateSurface(int width, int height, SDL_PixelFormat format) { (void)width; (void)height; (void)format; SDL_Unsupported(); return NULL; }
SDL_Surface *SDL_ConvertSurface(SDL_Surface *surface, SDL_PixelFormat format) { (void)surface; (void)format; SDL_Unsupported(); return NULL; }
void SDL_DestroySurface(SDL_Surface *surface) { (void)surface; }
SDL_PropertiesID SDL_GetSurfaceProperties(SDL_Surface *surface) { (void)surface; return 0; }
bool SDL_GetRectIntersection(const SDL_Rect *a, const SDL_Rect *b, SDL_Rect *result) { (void)a; (void)b; (void)result; return false; }

#ifndef SDL_PLATFORM_WINDOWS
/* Windows builds SDL's file-system code (its DirectInput driver uses it); elsewhere it's left out. */
void SDL_InitFilesystem(void) {}
void SDL_QuitFilesystem(void) {}
const char *SDL_GetExeName(void) { return NULL; }
char *SDL_GetPrefPath(const char *org, const char *app) { (void)org; (void)app; SDL_Unsupported(); return NULL; }
#endif

#if defined(__APPLE__)
/*
  The check behind Objective-C's `@available(...)`, which SDL's Apple controller code uses.
  It normally lives in clang's runtime library, which Rust doesn't link: a copy in Rust's own
  libraries stands in, but link-time optimisation (`lto = "thin"` or `"fat"`) removes it as
  unused, and the game then fails to link. This is the same check clang's runtime makes.
*/
typedef struct { uint32_t platform; uint32_t version; } z3d_build_version;
extern bool _availability_version_check(uint32_t count, z3d_build_version versions[]);
int32_t __isPlatformVersionAtLeast(uint32_t platform, uint32_t major, uint32_t minor, uint32_t subminor) {
    z3d_build_version wanted = { platform, (major << 16) | ((minor & 0xff) << 8) | (subminor & 0xff) };
    return _availability_version_check(1, &wanted);
}
#endif
