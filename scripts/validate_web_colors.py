"""Compare dynamic Groovy web colors with the original JavaFX implementation."""
import argparse
from hashlib import sha256
import os
from pathlib import Path
import random
import subprocess
from tempfile import TemporaryDirectory

from validate_groovy import generate
from verify_optional import JAVA_SHA256


SCRIPT = """import net.querz.mcaselector.config.ConfigProvider
import net.querz.mcaselector.io.mca.ChunkData
import net.querz.mcaselector.ui.Color

File dir = ConfigProvider.WORLD.worldDirs.region.parentFile.parentFile
File cases = new File(dir, 'colors.txt')
File output = new File(dir, 'colors.out')
if (System.getenv('EXPECT_GRAPHICS') == 'yes') {
    def fx = Class.forName('javafx.scene.paint.Color')
    def names = fx.fields.findAll { it.type == fx }.collect { it.name }.sort()
    assert names.size() == 148
    names.each { cases.append(it + '\\n', 'UTF-8') }
} else {
    try {
        Class.forName('javafx.scene.paint.Color')
        assert false : 'JavaFX was loaded in the headless comparison'
    } catch (ClassNotFoundException expected) {}
}
output.withWriter('UTF-8') { writer ->
    cases.eachLine('UTF-8') { value ->
        try {
            def c = new Color(value)
            writer.writeLine(c.toString() + ' ' + c.toInt() + ' ' + c.setAlphaPercent(0.25d).toInt())
        } catch (IllegalArgumentException badColor) {
            writer.writeLine('invalid')
        }
    }
}
int get(ChunkData data) { return 1 }
"""


def values():
    yield from ('', 'unknown', 'red ', ' red', 'DarkGrey', 'transparent', 'badbad', '#fffzzz',
                '0x#abc', '#12345', '#FFF', 'rgba(1,2,3)', 'rgb(1,2,3,4)', 'rgb(0.1,0,0)',
                'rgb(1 2 3)', 'rgb(1%,2%,3%', 'rgba(1,2,3,50%)', 'hsl(45,0.5,0.5)',
                'hsla(360,100%,50%,.5)', 'hsl(-300,100%,25%)', 'hsb(300,60%,50%)')
    rng = random.Random(1)
    for prefix in ('', '#', '0x', '0X'):
        for width in (3, 4, 6, 8):
            for _ in range(80):
                yield prefix + ''.join(rng.choices('0123456789abCDef', k=width))
    for _ in range(750):
        hue = rng.uniform(-1200, 1400)
        s, b, a = (rng.uniform(-30, 120) for _ in range(3))
        yield f'rgb({rng.randrange(-256, 390)},{rng.randrange(-256, 390)},{rng.randrange(-256, 390)})'
        yield f'rgba({s:.2f}%,{b:.4f}%,{rng.randrange(-30, 260)},{a/100:.4f})'
        yield f'hsl({hue:.4f},{s:.3f}%,{b:.2f}%)'
        yield f'hsla({hue:.1f},{s:.1f}%,{b:.1f}%,{a/100:.2f})'
    for v in range(256):
        yield f'rgba({v},{v},{v},{(v+0.5)/255:.15g})'
        yield f'rgb({v}%,{v/10}%,{v/2}%)'
        yield f'hsl({v},{v%101}%,50%)'


def compare(cli, jar, modules):
    if not __debug__ or sha256(jar.read_bytes()).hexdigest() != JAVA_SHA256:
        raise ValueError("Enable assertions and supply the MCA Selector 2.9 JAR")
    with TemporaryDirectory() as folder:
        root = Path(folder)
        world = root / 'world'
        generate(world)
        original = {p: p.read_bytes() for p in world.rglob('*.mca')}
        script = root / 'colors.groovy'
        script.write_text(SCRIPT, encoding='utf8')
        cases = root / 'colors.txt'
        cases.write_text('\n'.join(values()) + '\n', encoding='utf8')
        output = root / 'colors.out'
        results = []
        for graphics in (True, False):
            profile = root / ('javafx' if graphics else 'headless')
            profile.mkdir()
            env = dict(os.environ, EXPECT_GRAPHICS='yes' if graphics else 'no',
                       APPDATA=str(profile), LOCALAPPDATA=str(profile))
            env['JDK_JAVA_OPTIONS'] = f'-Duser.home="{profile}" -Djava.awt.headless=true'
            if graphics:
                env['JDK_JAVA_OPTIONS'] += f' --module-path="{modules}" --add-modules=javafx.graphics'
            run = subprocess.run([cli, '--trusted-groovy-jar', jar, '-m', 'sum', '-w', world,
                                  '--overlay-type', 'Script', '--overlay-script', script],
                                 env=env, cwd=root, capture_output=True, timeout=120)
            assert run.returncode == 0 and run.stdout.strip() == b'3', run.stderr[-2000:]
            results.append(output.read_text(encoding='utf8').splitlines())
            output.unlink()
            assert original == {p: p.read_bytes() for p in world.rglob('*.mca')}
        names = cases.read_text(encoding='utf8').splitlines()
        assert len(names) == sum(1 for _ in values()) + 148
        for value, expected, found in zip(names, *results, strict=True):
            assert expected == found, (value, expected, found)
        assert 'invalid' not in results[0][-148:] and 'invalid' in results[0]
        print(f"Matched {len(names):,} web colors and invalid inputs, including 148 JavaFX names")


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('cli', type=Path)
    parser.add_argument('jar', type=Path)
    parser.add_argument('modules', help='Absolute JavaFX 21 module path')
    args = parser.parse_args()
    compare(args.cli.resolve(strict=True), args.jar.resolve(strict=True), args.modules)
