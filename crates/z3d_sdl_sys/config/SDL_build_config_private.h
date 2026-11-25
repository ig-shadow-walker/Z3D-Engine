/*
  z3d's build of SDL 3: game controllers only (joysticks, gamepads, rumble, their sensors).
  No windows, audio or rendering: Bevy does those. Picked by SDL when SDL_PLATFORM_PRIVATE is
  defined (build.rs defines it). Modelled on Godot's, which uses SDL the same way.
*/

#pragma once

#ifdef __APPLE__
#include <TargetConditionals.h>
#endif

/* The C library, always: SDL's own replacements aren't needed. */
#define HAVE_LIBC 1
#define HAVE_FLOAT_H 1
#define HAVE_LIMITS_H 1
#define HAVE_MATH_H 1
#define HAVE_MEMORY_H 1
#define HAVE_STDARG_H 1
#define HAVE_STDDEF_H 1
#define HAVE_STDINT_H 1
#define HAVE_STDIO_H 1
#define HAVE_STDLIB_H 1
#define HAVE_STRING_H 1
#define HAVE_WCHAR_H 1
#if __has_include(<alloca.h>)
#define HAVE_ALLOCA_H 1
#endif
#if __has_include(<inttypes.h>)
#define HAVE_INTTYPES_H 1
#endif
#if __has_include(<malloc.h>)
#define HAVE_MALLOC_H 1
#endif
#if __has_include(<strings.h>)
#define HAVE_STRINGS_H 1
#endif
#if __has_include(<sys/types.h>)
#define HAVE_SYS_TYPES_H 1
#endif
#ifdef __GNUC__
#define HAVE_GCC_SYNC_LOCK_TEST_AND_SET 1
#endif

/* Everything but controllers is off. */
#define SDL_CPUINFO_DISABLED 1
#define SDL_AUDIO_DISABLED 1
#define SDL_PROCESS_DUMMY 1
#define SDL_VIDEO_DISABLED 1
#define SDL_CAMERA_DISABLED 1
#define SDL_DIALOG_DISABLED 1
#define SDL_GPU_DISABLED 1
#define SDL_RENDER_DISABLED 1
#define SDL_POWER_DISABLED 1
#define SDL_LEAN_AND_MEAN 1

#if defined(_WIN32)

#define SDL_PLATFORM_PRIVATE_NAME "Windows"
#define HAVE_DINPUT_H 1
#define HAVE_XINPUT_H 1
#if __has_include(<windows.gaming.input.h>)
#define HAVE_WINDOWS_GAMING_INPUT_H 1
#define SDL_JOYSTICK_WGI 1
#endif
#define SDL_JOYSTICK_DINPUT 1
#define SDL_JOYSTICK_HIDAPI 1
#define SDL_JOYSTICK_RAWINPUT 1
#define SDL_JOYSTICK_XINPUT 1
#define SDL_HAPTIC_DINPUT 1
#define SDL_LOADSO_WINDOWS 1
#define SDL_THREAD_GENERIC_COND_SUFFIX 1
#define SDL_THREAD_GENERIC_RWLOCK_SUFFIX 1
#define SDL_THREAD_WINDOWS 1
#define SDL_TIMER_WINDOWS 1
#define SDL_SENSOR_WINDOWS 1
#define SDL_FILESYSTEM_WINDOWS 1
#define SDL_FSOPS_WINDOWS 1

#elif defined(__linux__)

#define SDL_PLATFORM_PRIVATE_NAME "Linux"
#define HAVE_LINUX_INPUT_H 1
#define HAVE_PPOLL 1
/* Controllers plugged in and out are seen through /dev/input (inotify), without udev. */
#define HAVE_INOTIFY 1
#define HAVE_INOTIFY_INIT1 1
#define SDL_LOADSO_DLOPEN 1
#define SDL_HAPTIC_LINUX 1
#define SDL_TIMER_UNIX 1
#define SDL_JOYSTICK_LINUX 1
#define SDL_JOYSTICK_HIDAPI 1
#define SDL_INPUT_LINUXEV 1
#define SDL_SENSOR_DUMMY 1
#define SDL_THREAD_PTHREAD 1
#define SDL_THREAD_PTHREAD_RECURSIVE_MUTEX 1
#define SDL_FILESYSTEM_DUMMY 1
#define SDL_FSOPS_DUMMY 1

#elif defined(__APPLE__) && TARGET_OS_OSX

#define SDL_PLATFORM_PRIVATE_NAME "macOS"
#define SDL_HAPTIC_IOKIT 1
#define SDL_JOYSTICK_IOKIT 1
#define SDL_JOYSTICK_MFI 1
#define SDL_JOYSTICK_HIDAPI 1
#define SDL_LOADSO_DUMMY 1
#define SDL_SENSOR_DUMMY 1
#define SDL_TIMER_UNIX 1
#define SDL_THREAD_PTHREAD 1
#define SDL_THREAD_PTHREAD_RECURSIVE_MUTEX 1
#define SDL_FILESYSTEM_DUMMY 1
#define SDL_FSOPS_DUMMY 1

#elif defined(__APPLE__)

/* iPhone and iPad: Apple's GameController framework. */
#define SDL_PLATFORM_PRIVATE_NAME "iOS"
#define SDL_JOYSTICK_MFI 1
#define SDL_HAPTIC_DUMMY 1
#define SDL_LOADSO_DUMMY 1
#define SDL_SENSOR_DUMMY 1
#define SDL_TIMER_UNIX 1
#define SDL_THREAD_PTHREAD 1
#define SDL_THREAD_PTHREAD_RECURSIVE_MUTEX 1
#define SDL_FILESYSTEM_DUMMY 1
#define SDL_FSOPS_DUMMY 1
#define SDL_MAIN_HANDLED 1

#else
#error "z3d builds SDL for Windows, macOS, Linux and iOS only."
#endif
