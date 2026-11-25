/*
  On iPhone and iPad, SDL asks its own video code what the device is; that code isn't built
  (Bevy has the window), so these answer the same way it does.
*/

#import <UIKit/UIKit.h>
#include <stdbool.h>

bool SDL_IsIPad(void)
{
    return [UIDevice currentDevice].userInterfaceIdiom == UIUserInterfaceIdiomPad;
}

bool SDL_IsAppleTV(void)
{
    return [UIDevice currentDevice].userInterfaceIdiom == UIUserInterfaceIdiomTV;
}
