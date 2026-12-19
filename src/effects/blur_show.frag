#version 100

precision highp float;
uniform sampler2D tex;
uniform vec4 captured;
uniform vec4 clip;
uniform float radius;

void main() {
    vec2 place = (gl_FragCoord.xy - captured.xy) / (captured.zw - captured.xy);
    vec3 color = texture2D(tex, place).rgb;
    float gray = dot(color, vec3(0.299, 0.587, 0.114));
    color = clamp(mix(vec3(gray), color, 1.3), 0.0, 1.0);
    vec2 from_center = abs(gl_FragCoord.xy - (clip.xy + clip.zw) * 0.5);
    vec2 past_corner = from_center - ((clip.zw - clip.xy) * 0.5 - radius);
    float outside = length(max(past_corner, 0.0)) + min(max(past_corner.x, past_corner.y), 0.0) - radius;
    float coverage = clamp(0.5 - outside, 0.0, 1.0);
    gl_FragColor = vec4(color, 1.0) * coverage;
}
