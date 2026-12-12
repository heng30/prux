#!/usr/bin/env python3
"""把上游完整的 Noto Sans CJK SC Regular 裁成仓库内嵌的界面字体子集。

`assets/fonts/NotoSansCJKSC-Regular.otf` 会被 `src/modes/gui.rs` 用
`embedded_bytes!` 编进二进制，而 crates.io 的 `.crate` 压缩后上限是 10MiB：
完整字体（15.9MB，压缩后 10.6MB）单独就顶穿限额，因此仓库里存的是子集
（约 3.2MB，压缩后 2.3MB）。

子集保留的码位：
- ASCII、拉丁扩展、希腊、西里尔：`U+0000-024F`、`U+0370-04FF`
- 常用标点、箭头、制表符、几何图形、数学符号：`U+2000-2BFF`
- 假名与中日韩标点：`U+3000-30FF`、`U+31F0-31FF`
- 兼容表意符与全角形式：`U+FE30-FE4F`、`U+FF00-FFEF`
- GB2312 字符集全集（6763 个常用/次常用汉字及其符号区）

丢弃的部分（缺字由系统字体兜底）：韩文音节、CJK 扩展 A/B 区、生僻字与多数繁体字。
改码位范围就改下面的 `RANGES` / `GB_ENCODING`，再重跑本脚本。

用法：
    curl -LO https://github.com/notofonts/noto-cjk/raw/main/Sans/OTF/SimplifiedChinese/NotoSansCJKsc-Regular.otf
    python3 -m pip install fonttools
    python3 scripts/subset-font.py NotoSansCJKsc-Regular.otf

字体族名会被改成 `Prux Sans SC`，与 `src/modes/gui/theme.rs` 的 `UI_FONT_FAMILY` 对齐
（私有族名，避免被系统里同源的 Noto Sans CJK 顶掉）。
"""

import sys
from pathlib import Path

from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont

RANGES = [
    (0x0000, 0x024F),
    (0x0370, 0x04FF),
    (0x2000, 0x2BFF),
    (0x3000, 0x30FF),
    (0x31F0, 0x31FF),
    (0xFE30, 0xFE4F),
    (0xFF00, 0xFFEF),
]
GB_ENCODING = "gb2312"
FAMILY = "Prux Sans SC"
POSTSCRIPT = "PruxSansSC-Regular"
OUT = Path(__file__).resolve().parent.parent / "assets" / "fonts" / "NotoSansCJKSC-Regular.otf"


def gb_charset(encoding):
    """枚举某套双字节中文编码收录的全部字符（不依赖外部码表）。"""
    chars = set()
    for hi in range(0x81, 0xFF):
        for lo in list(range(0x40, 0x7F)) + list(range(0x80, 0xFF)):
            try:
                chars.add(bytes([hi, lo]).decode(encoding))
            except UnicodeDecodeError:
                continue
    return chars


def rename(font):
    """把字体族名改成私有名，其它名字（版权、OFL 许可）原样保留。"""
    for rec in font["name"].names:
        if rec.nameID in (1, 4, 16):
            rec.string = FAMILY
        elif rec.nameID == 6:
            rec.string = POSTSCRIPT


def main(src):
    codepoints = {cp for a, b in RANGES for cp in range(a, b + 1)}
    codepoints.update(ord(ch) for ch in gb_charset(GB_ENCODING))

    font = TTFont(src)
    rename(font)

    options = Options()
    options.layout_features = ["*"]
    options.name_IDs = ["*"]
    options.name_legacy = True
    options.name_languages = ["*"]
    options.glyph_names = True
    options.symbol_cmap = True
    options.legacy_cmap = True
    options.notdef_outline = True
    options.recommended_glyphs = True
    subsetter = Subsetter(options=options)
    subsetter.populate(unicodes=codepoints)
    subsetter.subset(font)

    OUT.parent.mkdir(parents=True, exist_ok=True)
    font.save(OUT, reorderTables=True)
    print(f"wrote {OUT} ({OUT.stat().st_size / 1048576:.2f} MiB, {len(font.getBestCmap())} 个字符)")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: subset-font.py <upstream NotoSansCJKsc-Regular.otf>")
    main(sys.argv[1])
