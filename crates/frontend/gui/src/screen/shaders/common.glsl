#version 150 core

// Shared by all filters. A filter is a function
//     vec3 effect(vec2 p)
// that returns the color of the screen at p. p counts pixels of the emulated
// picture from the top left corner: p.y = 3.5 is the middle of the 4th line.

uniform sampler2D uTexture;
uniform vec2 uSource; // Size of the emulated picture
uniform vec2 uOutput; // Size on the screen, in pixels of the window
uniform float uDot;   // Size of a phosphor dot, in pixels of the window
in vec2 uv;
out vec4 color;

vec3 effect(vec2 p);

void main() {
    color = vec4(clamp(effect(uv * uSource), 0.0, 1.0), 1.0);
}

// Light adds up linearly, colors in the picture do not (gamma)
vec3 toLight(vec3 c) { return c * c; }
vec3 toColor(vec3 light) { return sqrt(max(light, 0.0)); }

float luminance(vec3 c) { return dot(c, vec3(0.299, 0.587, 0.114)); }

// Pixel of the emulated picture
vec3 pixel(vec2 p) {
    vec2 inside = clamp(floor(p), vec2(0.0), uSource - 1.0);
    return texelFetch(uTexture, ivec2(inside), 0).rgb;
}

// The picture without effects. Averages the area that a pixel of the window
// covers: sharp in whole scales, and with even pixels in all others.
vec3 picture(vec2 p) {
    vec2 area = uSource / uOutput;
    vec2 start = p - area * 0.5;
    vec2 end = p + area * 0.5;
    vec3 sum = vec3(0.0);
    for (float y = floor(start.y); y < end.y; y++) {
        for (float x = floor(start.x); x < end.x; x++) {
            vec2 covered = min(vec2(x, y) + 1.0, end) - max(vec2(x, y), start);
            sum += pixel(vec2(x, y) + 0.5) * covered.x * covered.y;
        }
    }
    return sum / (area.x * area.y);
}

float gauss(float distance, float sigma) {
    float d = distance / sigma;
    return exp(-0.5 * d * d);
}

// Light of a CRT. An electron beam draws each line. `blur` is how much the
// picture smears along the line and `beam` how thick the line is, both as
// standard deviations in emulated pixels. The brightest lines are thicker, as on a
// real tube, so that their middle does not have to be brighter than white. The
// average light of the picture stays the same. Blur and beam grow with the pixels
// of the window, so lines that are too fine to show fade out instead of making a
// pattern.
vec3 crt(vec2 p, float blur, float beam) {
    vec2 area = uSource / uOutput * 0.5;
    float bright = max(beam, 0.42); // thickness of a white line
    vec2 sigma = sqrt(vec2(blur, bright) * vec2(blur, bright) + area * area);
    vec2 reach = sigma * 2.5;
    vec3 light = vec3(0.0);
    for (float y = floor(p.y - reach.y); y < p.y + reach.y; y++) {
        vec3 line = vec3(0.0);
        float total = 0.0;
        for (float x = floor(p.x - reach.x); x < p.x + reach.x; x++) {
            float weight = gauss(x + 0.5 - p.x, sigma.x);
            line += toLight(pixel(vec2(x, y) + 0.5)) * weight;
            total += weight;
        }
        line /= total;
        vec3 thickness = max(vec3(beam), line * bright);
        thickness = sqrt(thickness * thickness + area.y * area.y);
        vec3 d = (y + 0.5 - p.y) / thickness;
        light += line * exp(-0.5 * d * d) / thickness;
    }
    return light / 2.5066;
}

// Light through red, green and blue phosphor beside each other. `column` counts
// dots. The mask is weaker where a dot would have to be brighter than white, so
// bright colors keep their light and their hue.
vec3 phosphor(vec3 light, float column, float strength) {
    float index = mod(floor(column), 3.0);
    vec3 lit = vec3(index == 0.0, index == 1.0, index == 2.0);
    vec3 room = max(1.0 / max(light, 0.001) - 1.0, 0.0) * 0.5;
    return light * (1.0 + (lit * 3.0 - 1.0) * min(vec3(strength), room));
}

// Darker corners. 0 in the middle, `strength` in the corners.
float vignette(float strength) {
    vec2 d = uv * 2.0 - 1.0;
    float r = dot(d, d) * 0.5;
    return 1.0 - strength * r * r;
}
