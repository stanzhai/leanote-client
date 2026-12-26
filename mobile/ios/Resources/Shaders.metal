#include <SwiftUI/SwiftUI.h>
using namespace metal;

// 滚动水波（GLOSSARY「滚动水波」）：视口级的折射。
// 两个方向不同的正弦波叠加做位移，再按波形的梯度做 ±3% 的明暗闪动；水面固定在屏幕坐标。
// amp 由滚动速度驱动（0–10），为 0 时调用方直接关闭效果，不会走到这里。
[[stitchable]] half4 leanoteRipple(float2 position, SwiftUI::Layer layer, float time, float amp) {
    constexpr float k1 = 0.055;   // 主波：波长约 114pt
    constexpr float k2 = 0.045;   // 斜向次波
    float2 p = position;
    p.x += amp * (sin(position.y * k1 + time * 3.1) + 0.5 * sin((position.x + position.y) * k2 - time * 2.3));
    p.y += amp * 0.35 * sin(position.x * 0.05 + time * 2.0);
    half4 c = layer.sample(p);
    float shade = 1.0 + 0.03 * (amp / 10.0) * cos(position.y * k1 + time * 3.1);
    return half4(c.rgb * half(shade), c.a);
}
