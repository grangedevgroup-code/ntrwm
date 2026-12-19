#version 100

precision highp float;
uniform sampler2D tex;
uniform vec2 step_size;
varying vec2 place;

void main() {
    vec4 sum = texture2D(tex, place) * 4.0;
    sum += texture2D(tex, place - step_size);
    sum += texture2D(tex, place + step_size);
    sum += texture2D(tex, place + vec2(step_size.x, -step_size.y));
    sum += texture2D(tex, place + vec2(-step_size.x, step_size.y));
    gl_FragColor = sum / 8.0;
}
