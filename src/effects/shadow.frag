#version 100

precision highp float;
uniform vec4 source;
uniform vec4 clip;
uniform float radius;
uniform float reach;
uniform float strength;

float distance_to(vec4 area) {
    vec2 from_center = abs(gl_FragCoord.xy - (area.xy + area.zw) * 0.5);
    vec2 past_corner = from_center - ((area.zw - area.xy) * 0.5 - radius);
    return length(max(past_corner, 0.0)) + min(max(past_corner.x, past_corner.y), 0.0) - radius;
}

void main() {
    float fade = clamp(1.0 - distance_to(source) / reach, 0.0, 1.0);
    float outside = clamp(distance_to(clip) + 0.5, 0.0, 1.0);
    gl_FragColor = vec4(0.0, 0.0, 0.0, strength * fade * fade * outside);
}
