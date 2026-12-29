// VHS tape: little detail, colors that smear to the right, lines that do not
// quite start at the same place, noise and a torn edge at the bottom
float signal(vec2 p) {
    ivec3 place = ivec3(ivec2(p), int(uFrame));
    float noise = random(place) - 0.5;
    // Spots without magnetic layer, a few in every picture
    place.x /= int(20.0 * perLine()) + 1;
    float dropout = step(0.9996, random(place + ivec3(0, 0, 5000)));
    return luminance(pixel(p)) + noise * 0.13 + dropout * 0.4;
}

vec3 effect(vec2 p) {
    int line = int(p.y);
    float shake = random(ivec3(line, 7, int(uFrame))) - 0.5;
    float wave = sin(p.y / uSource.y * 9.0 + uFrame * 0.05);
    // The tape recorder changes to its other head just before the last lines
    float torn = smoothstep(0.965, 1.0, uv.y);
    float shift = shake * (0.35 + torn * 8.0) + wave * 0.25 + torn * torn * 12.0;
    p.x += shift * perLine();
    vec3 light = tv(p, 0.95 * perLine(), 4.0 * perLine(), 0.34, 0.0);
    light = mix(vec3(luminance(light)), light, 0.88) * 0.97 + 0.004;
    return toColor(slotMask(light * vignette(0.2), 0.1));
}
