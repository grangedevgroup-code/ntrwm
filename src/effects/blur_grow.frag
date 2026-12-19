#version 100

precision highp float;
uniform sampler2D tex;
uniform vec2 step_size;
varying vec2 place;

void main() {
    vec4 sum = texture2D(tex, place + vec2(-step_size.x * 2.0, 0.0));
    sum += texture2D(tex, place + vec2(step_size.x * 2.0, 0.0));
    sum += texture2D(tex, place + vec2(0.0, step_size.y * 2.0));
    sum += texture2D(tex, place + vec2(0.0, -step_size.y * 2.0));
    sum += texture2D(tex, place + vec2(-step_size.x, step_size.y)) * 2.0;
    sum += texture2D(tex, place + vec2(step_size.x, step_size.y)) * 2.0;
    sum += texture2D(tex, place + vec2(step_size.x, -step_size.y)) * 2.0;
    sum += texture2D(tex, place + vec2(-step_size.x, -step_size.y)) * 2.0;
    gl_FragColor = sum / 12.0;
}
