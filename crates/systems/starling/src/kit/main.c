/* A first game in C: move the bird and catch the star. */
#include "starling.h"

/* From art.s16 */
extern const char tune[];

static int x = 120, y = 100;
static int star_x = 40, star_y = 60;
static int score = 0;

static void show_score(void) {
    cls(1);
    print("CATCH THE STAR", 8, 8, 7, 1, NONE);
    for (int i = 0; i < score && i < 24; i++) print("*", 8 + i * 8, 24, 10, 1, NONE);
}

void init(void) {
    show_score();
    music(0, tune, 8, TRIANGLE, FIXED(0.5), 1);
}

void update(void) {
    if (btn(LEFT, 1)) x -= 2;
    if (btn(RIGHT, 1)) x += 2;
    if (btn(UP, 1)) y -= 2;
    if (btn(DOWN, 1)) y += 2;
    if (hit(x, y, 16, 16, star_x, star_y, 12, 12)) {
        score++;
        star_x = rnd(FIXED(240)) >> 16;
        star_y = 40 + (rnd(FIXED(160)) >> 16);
        sfx(SOUND_COIN, 5);
        show_score();
    }
}

void draw(void) {
    spr(1, x, y, 0, 0, 0, 1, 1);
    spr(2, star_x, star_y, 0, 0, 0, 1, 1);
}
