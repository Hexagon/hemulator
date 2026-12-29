// Shared by the color TVs. A filter that uses it also writes a function
//     float signal(vec2 p)
// that returns the brightness that arrives for the pixel at p.
float signal(vec2 p);

// A TV shows about as much detail in a picture of any width. Widths in these
// filters are for 256 pixels in a line, and multiplied with this.
float perLine() { return uSource.x / 256.0; }

// Random number from 0 to 1
float random(ivec3 cell) {
    uvec3 v = uvec3(cell) * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> 16u;
    v.x += v.y * v.z;
    return float(v.x >> 8u) / 16777216.0;
}

// Color in one line: red and blue without the brightness, smeared along the
// line. The third value tells how much the color changes there.
vec3 chroma(vec2 p, float smear) {
    float width = max(floor(smear * 0.5), 1.0); // reads every pixel or fewer
    vec2 sum = vec2(0.0);
    vec2 change = vec2(0.0);
    float total = 0.0;
    float start = floor((p.x - smear * 2.0) / width) * width;
    for (float x = start; x < p.x + smear * 2.0; x += width) {
        float d = x + width * 0.5 - p.x;
        float weight = gauss(d, smear);
        vec3 c = pixel(vec2(x + width * 0.5, p.y));
        vec2 difference = (c.rb - luminance(c)) * weight;
        sum += difference;
        change += difference * sign(d);
        total += weight;
    }
    return vec3(sum, length(change)) / total;
}

// Light of a TV that gets brightness and color in one signal. `blur` is for
// the brightness, `smear` for the color and `beam` as in `crt`. `crawl` is how
// strong the color shows as moving dots where it changes.
vec3 tv(vec2 p, float blur, float smear, float beam, float crawl) {
    vec2 area = uSource / uOutput * 0.5;
    vec2 sigma = sqrt(vec2(blur, 0.42) * vec2(blur, 0.42) + area * area);
    vec2 reach = sigma * 2.5;

    // The color comes a little late, and is a mix of two lines
    vec2 source = vec2(p.x - smear * 0.3, floor(p.y - 0.5) + 0.5);
    vec3 above = chroma(source, smear);
    vec3 below = chroma(source + vec2(0.0, 1.0), smear);
    vec3 tint = mix(above, below, p.y - source.y);
    vec3 difference = vec3(tint.x, dot(tint.xy, vec2(-0.509, -0.194)), tint.y);

    vec3 light = vec3(0.0);
    for (float y = floor(p.y - reach.y); y < p.y + reach.y; y++) {
        float brightness = 0.0;
        float total = 0.0;
        for (float x = floor(p.x - reach.x); x < p.x + reach.x; x++) {
            float weight = gauss(x + 0.5 - p.x, sigma.x);
            brightness += signal(vec2(x, y) + 0.5) * weight;
            total += weight;
        }
        brightness /= total;
        // The color carrier has 190 waves in the visible part of a line
        float wave = cos((uv.x * 380.0 + y + uFrame) * 3.14159);
        brightness += tint.z * crawl * wave;
        vec3 line = toLight(clamp(brightness + difference, 0.0, 1.0));
        light += beamLight(line, y + 0.5 - p.y, beam);
    }
    return light;
}
