// Used only by dynamic Groovy color constructors in headless workers.
// JavaFX-enabled scripts keep the constructor from the supplied JAR.
@CompileStatic
final class McaSelectorWebColor {
    private static final Map<String, String> NAMES = namedColors()

    // SVG color values adapted from svgtypes 0.16.2, src/colors.rs.
    // Copyright 2021 the SVG Types Authors. Apache-2.0 OR MIT.
    // Store the alpha byte last, including for transparent.
    private static Map<String, String> namedColors() {
        String colors = '''aliceblue:f0f8ffff antiquewhite:faebd7ff aqua:00ffffff aquamarine:7fffd4ff azure:f0ffffff beige:f5f5dcff
bisque:ffe4c4ff black:000000ff blanchedalmond:ffebcdff blue:0000ffff blueviolet:8a2be2ff brown:a52a2aff
burlywood:deb887ff cadetblue:5f9ea0ff chartreuse:7fff00ff chocolate:d2691eff coral:ff7f50ff
cornflowerblue:6495edff cornsilk:fff8dcff crimson:dc143cff cyan:00ffffff darkblue:00008bff
darkcyan:008b8bff darkgoldenrod:b8860bff darkgray:a9a9a9ff darkgreen:006400ff darkgrey:a9a9a9ff
darkkhaki:bdb76bff darkmagenta:8b008bff darkolivegreen:556b2fff darkorange:ff8c00ff darkorchid:9932ccff
darkred:8b0000ff darksalmon:e9967aff darkseagreen:8fbc8fff darkslateblue:483d8bff darkslategray:2f4f4fff
darkslategrey:2f4f4fff darkturquoise:00ced1ff darkviolet:9400d3ff deeppink:ff1493ff deepskyblue:00bfffff
dimgray:696969ff dimgrey:696969ff dodgerblue:1e90ffff firebrick:b22222ff floralwhite:fffaf0ff
forestgreen:228b22ff fuchsia:ff00ffff gainsboro:dcdcdcff ghostwhite:f8f8ffff gold:ffd700ff
goldenrod:daa520ff gray:808080ff green:008000ff greenyellow:adff2fff grey:808080ff honeydew:f0fff0ff
hotpink:ff69b4ff indianred:cd5c5cff indigo:4b0082ff ivory:fffff0ff khaki:f0e68cff lavender:e6e6faff
lavenderblush:fff0f5ff lawngreen:7cfc00ff lemonchiffon:fffacdff lightblue:add8e6ff lightcoral:f08080ff
lightcyan:e0ffffff lightgoldenrodyellow:fafad2ff lightgray:d3d3d3ff lightgreen:90ee90ff
lightgrey:d3d3d3ff lightpink:ffb6c1ff lightsalmon:ffa07aff lightseagreen:20b2aaff lightskyblue:87cefaff
lightslategray:778899ff lightslategrey:778899ff lightsteelblue:b0c4deff lightyellow:ffffe0ff
lime:00ff00ff limegreen:32cd32ff linen:faf0e6ff magenta:ff00ffff maroon:800000ff
mediumaquamarine:66cdaaff mediumblue:0000cdff mediumorchid:ba55d3ff mediumpurple:9370dbff
mediumseagreen:3cb371ff mediumslateblue:7b68eeff mediumspringgreen:00fa9aff mediumturquoise:48d1ccff
mediumvioletred:c71585ff midnightblue:191970ff mintcream:f5fffaff mistyrose:ffe4e1ff moccasin:ffe4b5ff
navajowhite:ffdeadff navy:000080ff oldlace:fdf5e6ff olive:808000ff olivedrab:6b8e23ff orange:ffa500ff
orangered:ff4500ff orchid:da70d6ff palegoldenrod:eee8aaff palegreen:98fb98ff paleturquoise:afeeeeff
palevioletred:db7093ff papayawhip:ffefd5ff peachpuff:ffdab9ff peru:cd853fff pink:ffc0cbff plum:dda0ddff
powderblue:b0e0e6ff purple:800080ff red:ff0000ff rosybrown:bc8f8fff royalblue:4169e1ff
saddlebrown:8b4513ff salmon:fa8072ff sandybrown:f4a460ff seagreen:2e8b57ff seashell:fff5eeff
sienna:a0522dff silver:c0c0c0ff skyblue:87ceebff slateblue:6a5acdff slategray:708090ff
slategrey:708090ff snow:fffafaff springgreen:00ff7fff steelblue:4682b4ff tan:d2b48cff teal:008080ff
thistle:d8bfd8ff tomato:ff6347ff transparent:00000000 turquoise:40e0d0ff violet:ee82eeff wheat:f5deb3ff
white:ffffffff whitesmoke:f5f5f5ff yellow:ffff00ff yellowgreen:9acd32ff
'''
        Map<String, String> names = new HashMap<>()
        for (String entry : colors.split('\\s+')) {
            int colon = entry.indexOf(':')
            names.put(entry.substring(0, colon), entry.substring(colon + 1))
        }
        return names
    }

    static double[] parse(String literal) {
        String text = literal.toLowerCase(Locale.ROOT)
        if (text.startsWith('#')) return hex(text.substring(1))
        if (text.startsWith('0x')) return hex(text.substring(2))
        if (text.startsWith('rgb(') || text.startsWith('rgba(')) return function(text, false)
        if (text.startsWith('hsl(') || text.startsWith('hsla(')) return function(text, true)
        return hex(NAMES.getOrDefault(text, text))
    }

    private static double[] hex(String digits) {
        int length = digits.length()
        if (length != 3 && length != 4 && length != 6 && length != 8) {
            throw new IllegalArgumentException('Invalid color specification')
        }
        int width = length <= 4 ? 1 : 2
        double[] rgba = new double[] { 0d, 0d, 0d, 1d }
        for (int offset = 0, i = 0; offset < length; offset += width, i++) {
            int value = Integer.parseInt(digits.substring(offset, offset + width), 16)
            if (value < 0) throw new IllegalArgumentException('Invalid color specification')
            rgba[i] = (float) (value / (width == 1 ? 15d : 255d))
        }
        return rgba
    }

    private static double unit(double value) {
        return Math.max(0d, Math.min(1d, value))
    }

    private static double component(String input, boolean requirePercent) {
        if (input.endsWith('%')) {
            return unit(Double.parseDouble(input.substring(0, input.length() - 1)) / 100d)
        }
        if (requirePercent) throw new IllegalArgumentException('Expected a percentage')
        return unit(Integer.parseInt(input) / 255d)
    }

    private static double[] function(String text, boolean hue) {
        int start = text.indexOf('(') + 1
        int end = text.indexOf(')', start)
        if (end < 0) throw new IllegalArgumentException('Invalid color specification')
        String[] values = text.substring(start, end).split(',', 5)
        boolean hasAlpha = text.startsWith('rgba(') || text.startsWith('hsla(')
        if (values.length != (hasAlpha ? 4 : 3)) throw new IllegalArgumentException('Invalid color specification')
        for (int i = 0; i < values.length; i++) values[i] = values[i].trim()
        double alpha = values.length == 3 ? 1d : unit(Double.parseDouble(values[3]))
        double b = component(values[1], hue)
        double c = component(values[2], hue)
        if (hue) return hsb(Double.parseDouble(values[0]), b, c, alpha)
        return new double[] { (float) component(values[0], false), (float) b, (float) c, (float) alpha }
    }

    // JavaFX web colors interpret hsl()'s third channel as brightness.
    // Store each channel at the same single precision as its Color object.
    private static double[] hsb(double degrees, double saturation, double brightness, double alpha) {
        double sector = ((degrees % 360d + 360d) % 360d) / 60d
        double fraction = sector - Math.floor(sector)
        double top = (float) brightness
        double low = (float) (brightness * (1d - saturation))
        double falling = (float) (brightness * (1d - saturation * fraction))
        double rising = (float) (brightness * (1d - saturation * (1d - fraction)))
        double a = (float) alpha
        switch ((int) sector) {
            case 0: return new double[] { top, rising, low, a }
            case 1: return new double[] { falling, top, low, a }
            case 2: return new double[] { low, top, rising, a }
            case 3: return new double[] { low, falling, top, a }
            case 4: return new double[] { rising, low, top, a }
            default: return new double[] { top, low, falling, a }
        }
    }
}
