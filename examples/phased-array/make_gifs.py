# /// script
# requires-python = ">=3.12"
# dependencies = [
#     "matplotlib>=3.11.2",
#     "numpy>=2.5.5",
#     "pillow>=13.0.0",
# ]
# ///
"""Draws the GIFs of the phased array talk.

    uv run make_gifs.py

The waves are computed, not drawn by hand: each picture adds up the waves of
all elements. Lengths are in wavelengths and times in wave periods, so the
speed of the wave is 1.
"""

from collections.abc import Callable
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import matplotlib as mpl

mpl.use("Agg")

import matplotlib.pyplot as plt
import numpy as np
from matplotlib.axes import Axes
from matplotlib.backends.backend_agg import FigureCanvasAgg
from matplotlib.figure import Figure
from numpy.typing import NDArray
from PIL import Image

HERE = Path(__file__).parent

# The slide's colors. The GIFs have the same background, so they have no edge.
BACKGROUND = "#0f141c"
BLUE = "#338ced"
ORANGE = "#e76624"
INK = "#efefef"
MUTED = "#9ca3af"
GRID = "#262d38"

type Array = NDArray[np.float64]


def rgb(color: str) -> Array:
    return np.array([int(color[i : i + 2], 16) for i in (1, 3, 5)], dtype=float)


def element_positions(count: int, spacing: float) -> Array:
    """Positions along the array, centered on 0, in wavelengths."""
    return (np.arange(count) - (count - 1) / 2) * spacing


def array_factor(angles: Array, count: int, spacing: float, steer: float) -> Array:
    """Relative amplitude (0 to 1) towards `angles`, in radians."""
    step = 2 * np.pi * spacing * (np.sin(angles) - np.sin(steer))
    n = np.arange(count) - (count - 1) / 2
    return np.abs(np.exp(1j * np.outer(step, n)).sum(axis=1)) / count


def save(name: str, frames: list[Image.Image], milliseconds: int) -> str:
    path = HERE / name
    frames[0].save(
        path,
        save_all=True,
        append_images=frames[1:],
        duration=milliseconds,
        loop=0,
        optimize=False,
    )
    width, height = frames[0].size
    kib = path.stat().st_size / 1024
    return f"{name}: {len(frames)} frames, {width}x{height}, {kib:.0f} KiB"


# --- Wave fields -----------------------------------------------------------

# Shades from blue over the background to orange; odd, so that 0 is one. More
# shades look smoother but make larger files.
LEVELS = 25


def field_palette() -> list[int]:
    """Blue for troughs, the background for no wave, orange for crests."""
    shades = []
    for level in np.linspace(-1, 1, LEVELS):
        end = rgb(ORANGE if level > 0 else BLUE)
        shades.append(rgb(BACKGROUND) + (end - rgb(BACKGROUND)) * abs(level))
    shades += [rgb(INK), rgb(BACKGROUND)]
    return [round(c) for shade in shades for c in shade]


def field_gif(
    name: str,
    *,
    size: tuple[int, int],
    width: float,
    count: int,
    spacing: float = 0.5,
    steer: Callable[[float], float] = lambda _: 0.0,
    frames: int,
    periods: int = 1,
    gain: float = 1.0,
    center: float = 0.0,
    fade_left: float = 0.0,
) -> str:
    """The wave above an array that lies along the bottom edge.

    `width` is the width of the picture in wavelengths. `steer` gives the beam
    direction in radians at a point in the loop, from 0 to 1. The beam is taken
    to turn slowly compared to the wave, so each frame is a steady beam.
    """
    columns, rows = size
    pixel = width / columns
    margin = 14 * pixel
    x = (np.arange(columns) + 0.5) * pixel - width / 2 - center
    y = (rows - np.arange(rows) - 0.5) * pixel - margin
    grid_x, grid_y = np.meshgrid(x, y)
    positions = element_positions(count, spacing)
    distances = [np.hypot(grid_x - p, grid_y) for p in positions]

    # The elements themselves, as dots with a ring in the background color.
    nearest = np.min(distances, axis=0) / pixel
    ring, dot = nearest < 6, nearest < 3.6
    fade = np.clip((x + width / 2 + center) / fade_left, 0, 1) if fade_left else 1.0
    above = np.clip(grid_y / (2 * pixel), 0, 1)

    images = []
    for turn in np.arange(frames) / frames:
        step = -2 * np.pi * np.sin(steer(turn))
        total = np.zeros_like(grid_x)
        for position, distance in zip(positions, distances, strict=True):
            phase = 2 * np.pi * (turn * periods - distance) + step * position
            total += np.cos(phase) / np.sqrt(distance + 0.3)
        shown = np.tanh(gain * total / np.sqrt(count)) * fade * above
        index = np.rint((shown + 1) / 2 * (LEVELS - 1)).astype(np.uint8)
        index[ring] = LEVELS + 1
        index[dot] = LEVELS
        image = Image.fromarray(index)
        image.putpalette(field_palette())
        images.append(image)
    return save(name, images, 50)


def title() -> str:
    return field_gif(
        "title.gif",
        size=(360, 420),
        width=15,
        count=12,
        steer=lambda _: np.radians(-24),
        center=1.5,
        frames=16,
        gain=1.3,
        fade_left=5,
    )


def elements(count: int) -> str:
    return field_gif(
        f"elements-{count}.gif",
        size=(300, 300),
        width=12,
        count=count,
        frames=16,
        gain=1.3,
    )


def steer() -> str:
    return field_gif(
        "steer.gif",
        size=(520, 180),
        width=30,
        count=16,
        steer=lambda turn: np.radians(50) * np.sin(2 * np.pi * turn),
        frames=48,
        periods=6,
        gain=1.2,
    )


# --- Plots -----------------------------------------------------------------


def setup_plots() -> None:
    plt.rcParams.update(
        {
            "figure.facecolor": BACKGROUND,
            "axes.facecolor": BACKGROUND,
            "axes.edgecolor": MUTED,
            "axes.labelcolor": MUTED,
            "axes.spines.top": False,
            "axes.spines.right": False,
            "axes.linewidth": 1,
            "axes.titlecolor": INK,
            "axes.titlelocation": "left",
            "axes.titlesize": 17,
            "axes.grid": True,
            "axes.axisbelow": True,
            "grid.color": GRID,
            "grid.linewidth": 1,
            "xtick.color": MUTED,
            "ytick.color": MUTED,
            "text.color": INK,
            "font.family": ["Helvetica Neue", "Arial", "DejaVu Sans"],
            "font.size": 15,
            "mathtext.fontset": "stixsans",
            "lines.linewidth": 2.4,
            "lines.solid_capstyle": "round",
        }
    )


def picture(figure: Figure) -> Image.Image:
    canvas = FigureCanvasAgg(figure)
    canvas.draw()
    return Image.fromarray(np.asarray(canvas.buffer_rgba())).convert("RGB")


def with_shared_colors(images: list[Image.Image]) -> list[Image.Image]:
    """Gives all frames one small palette that has the exact background."""
    sample = Image.new("RGB", (images[0].width, images[0].height * 3))
    for i in range(3):
        sample.paste(images[i * (len(images) - 1) // 2], (0, i * images[0].height))
    common = sample.quantize(28, method=Image.Quantize.MEDIANCUT).getpalette() or []
    exact = [rgb(c) for c in (BACKGROUND, BLUE, ORANGE, INK)]
    # Shades of the background would show as an edge on the slide.
    others = [
        color
        for color in np.array(common, dtype=float).reshape(-1, 3)
        if np.abs(color - rgb(BACKGROUND)).sum() > 8
    ]
    palette = Image.new("P", (1, 1))
    palette.putpalette(np.array(exact + others).astype(np.uint8).tobytes())
    return [i.quantize(palette=palette, dither=Image.Dither.NONE) for i in images]


def angle_axis(axes: Axes) -> None:
    axes.set_xlim(-90, 90)
    axes.set_xticks(range(-90, 91, 30))


def phasors() -> str:
    """Each element is an arrow; the wave in a direction is their sum."""
    setup_plots()
    count, spacing, frames = 8, 0.5, 72
    angles = np.radians(np.linspace(-90, 90, 721))
    pattern = array_factor(angles, count, spacing, 0)
    images = []
    for turn in np.arange(frames) / frames:
        angle = np.radians(42) * np.sin(2 * np.pi * turn)
        n = np.arange(count) - (count - 1) / 2
        arrows = np.exp(2j * np.pi * spacing * n * np.sin(angle)) / count
        tips = np.concatenate([[0], np.cumsum(arrows)])

        figure, (left, right) = plt.subplots(
            1, 2, figsize=(9.6, 3.8), dpi=80, width_ratios=[1.35, 1]
        )
        left.set_title("Waves of 8 elements, added up", pad=30)
        left.set(xlim=(-0.3, 1.08), ylim=(-0.4, 0.4), aspect="equal")
        left.set_yticks([-0.3, 0, 0.3])
        left.set(xlabel="In phase (relative)", ylabel="Out of phase (relative)")
        style = {"angles": "xy", "scale_units": "xy", "scale": 1, "zorder": 3}
        left.quiver(
            tips.real[:-1], tips.imag[:-1], arrows.real, arrows.imag,
            color=BLUE, width=0.011, headwidth=4, headlength=4,
            headaxislength=3.6, **style,
        )  # fmt: skip
        total = tips[-1]
        left.plot([0, total.real], [0, total.imag], color=ORANGE, lw=4, zorder=2)
        left.plot(
            total.real, total.imag, "o", ms=10, color=ORANGE, mec=BACKGROUND, mew=2,
            zorder=4,
        )  # fmt: skip
        left.plot([], [], color=BLUE, label="one element")
        left.plot([], [], color=ORANGE, lw=4, label="sum")
        left.legend(
            frameon=False, loc="lower left", bbox_to_anchor=(-0.02, 1), ncols=2,
            fontsize=12, borderaxespad=0,
        )  # fmt: skip

        right.set_title("Strength in each direction", pad=30)
        right.fill_between(np.degrees(angles), pattern, color=ORANGE, alpha=0.1, lw=0)
        right.plot(np.degrees(angles), pattern, color=ORANGE)
        here = np.degrees(angle)
        right.axvline(here, color=MUTED, lw=1)
        right.plot(
            here, abs(total), "o", ms=11, color=ORANGE, mec=BACKGROUND, mew=2, zorder=4
        )
        angle_axis(right)
        right.set_ylim(0, 1.08)
        right.set(xlabel=r"Direction $\theta$ (°)", ylabel="Amplitude (relative)")
        figure.tight_layout(w_pad=2.5)
        images.append(picture(figure))
        plt.close(figure)
    return save("phasors.gif", with_shared_colors(images), 60)


def delays() -> str:
    """Elements that fire one after another build a slanted wavefront."""
    setup_plots()
    frames, repeat, steer = 40, 3.0, np.radians(30)
    x = np.arange(8) * 1.0
    late = x * np.sin(steer)
    towards = np.array([np.sin(steer), np.cos(steer)])
    curve = np.linspace(0, np.pi, 181)
    images = []
    for time in np.arange(frames) * repeat / frames:
        figure, axes = plt.subplots(figsize=(6.6, 4.9), dpi=80)
        for pulse in range(6):
            radii = time + pulse * repeat - late
            for position, radius in zip(x, radii, strict=True):
                if 0 < radius < 9:
                    axes.plot(
                        position + radius * np.cos(curve), radius * np.sin(curve),
                        color=BLUE, lw=1.3, alpha=0.75 * (1 - radius / 9),
                    )  # fmt: skip
            sent = radii > 0
            if sent.sum() > 1:
                points = (np.column_stack([x, np.zeros(8)]) + np.outer(radii, towards))[
                    sent
                ]
                axes.plot(points[:, 0], points[:, 1], color=ORANGE, lw=3.4, zorder=3)
        # An element lights up when it fires, then dims.
        for position, wait in zip(x, late, strict=True):
            glow = np.exp(-3 * ((time - wait) % repeat))
            color = (rgb(MUTED) + (rgb(INK) - rgb(MUTED)) * glow) / 255
            axes.plot(
                position, 0, "o", ms=9 + 6 * glow, color=tuple(color), mec=BACKGROUND,
                mew=2, zorder=5, clip_on=False,
            )  # fmt: skip
        axes.plot([], [], color=BLUE, lw=1.5, label="wave from one element")
        axes.plot([], [], color=ORANGE, lw=3.4, label="wavefront")
        axes.legend(
            frameon=False, loc="lower left", bbox_to_anchor=(-0.02, 1.0), ncols=2,
            fontsize=12, borderaxespad=0,
        )  # fmt: skip
        axes.set(xlim=(-1.5, 10.5), ylim=(0, 7.6), aspect="equal")
        axes.set_xticks(range(0, 11, 2))
        axes.set_yticks(range(0, 8, 2))
        axes.set(xlabel=r"Along the array ($d$)", ylabel=r"Away from it ($d$)")
        axes.grid(visible=False)
        figure.tight_layout()
        images.append(picture(figure))
        plt.close(figure)
    return save("delays.gif", with_shared_colors(images), 60)


def grating() -> str:
    """Moving the elements apart lets a second beam in."""
    setup_plots()
    frames, count, steer = 72, 8, np.radians(30)
    angles = np.radians(np.linspace(-90, 90, 1441))
    images = []
    for turn in np.arange(frames) / frames:
        spacing = 0.75 - 0.25 * np.cos(2 * np.pi * turn)
        pattern = array_factor(angles, count, spacing, steer)
        level = 20 * np.log10(np.maximum(pattern, 1e-4))
        figure, axes = plt.subplots(figsize=(7.4, 4.5), dpi=80)
        axes.plot(np.degrees(angles), level, color=BLUE)
        axes.fill_between(np.degrees(angles), level, -40, color=BLUE, alpha=0.1, lw=0)
        axes.annotate("beam", (30, 0), (0, 12), textcoords="offset points", ha="center")
        # The second beam is where the path difference is one wavelength more.
        second = np.sin(steer) - 1 / spacing
        if second >= -1:
            at = np.degrees(np.arcsin(second))
            axes.plot(
                at, 0, "o", ms=11, color=ORANGE, mec=BACKGROUND, mew=2, zorder=4,
                clip_on=False,
            )  # fmt: skip
            axes.annotate(
                "unwanted beam", (max(at, -76), 0), (0, 12),
                textcoords="offset points", ha="center",
            )  # fmt: skip
        axes.set_title(rf"Spacing $d$ = {spacing:.2f} $\lambda$", pad=30, fontsize=17)
        angle_axis(axes)
        axes.set_ylim(-30, 0)
        axes.set_yticks(range(-30, 1, 10))
        axes.set(xlabel=r"Direction $\theta$ (°)", ylabel="Strength (dB)")
        figure.tight_layout()
        images.append(picture(figure))
        plt.close(figure)
    return save("grating.gif", with_shared_colors(images), 70)


def main() -> None:
    with ProcessPoolExecutor() as pool:
        jobs = [pool.submit(job) for job in (title, steer, phasors, delays, grating)]
        jobs += [pool.submit(elements, count) for count in (1, 2, 8)]
        for job in jobs:
            print(job.result())


if __name__ == "__main__":
    main()
