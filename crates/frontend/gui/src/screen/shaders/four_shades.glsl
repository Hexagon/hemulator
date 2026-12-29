// Shared by the first Game Boys: an LCD with four shades of grey

// Light of the pixels around p, 0 to 1. Averages like `picture`. A picture with
// more shades gets patterns of two shades (dithering).
float shades(vec2 p) {
    vec2 area = uSource / uOutput;
    vec2 start = p - area * 0.5;
    vec2 end = p + area * 0.5;
    float sum = 0.0;
    for (float y = floor(start.y); y < end.y; y++) {
        for (float x = floor(start.x); x < end.x; x++) {
            vec2 covered = min(vec2(x, y) + 1.0, end) - max(vec2(x, y), start);
            ivec2 at = ivec2(mod(vec2(x, y), 4.0));
            ivec2 bits = ivec2(at.x ^ at.y, at.y);
            ivec2 order = (bits & 1) * 4 + (bits >> 1);
            float threshold = (float(order.x * 2 + order.y) + 0.5) / 16.0;
            float light = luminance(pixel(vec2(x, y) + 0.5)) * 3.0;
            sum += min(floor(light + threshold), 3.0) / 3.0 * covered.x * covered.y;
        }
    }
    return sum / (area.x * area.y);
}

// Light of an LCD without backlight. Dark pixels leave a weak shadow on the
// background behind them.
float reflected(vec2 p, float shadow) {
    float light = shades(p);
    float behind = shades(p - 0.35);
    light = mix(light, 1.0, gap(p) * 0.3);
    return light * (1.0 - (1.0 - behind) * shadow);
}
