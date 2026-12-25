#!/usr/bin/env python3
"""Makes web/world-map-r300.json, the outlines that the map of photos is drawn from.

    for name in land minor_islands lakes admin_0_boundary_lines_land; do
      curl -O https://raw.githubusercontent.com/nvkelso/natural-earth-vector/v5.1.2/geojson/ne_10m_$name.geojson
    done
    python3 scripts/build_world_map.py .

The data is from Natural Earth (https://www.naturalearthdata.com) and in the public domain. Lines are made
simpler until they are off by about 600 metres, which is less than the data itself is. The file holds a list of lines for each layer. A line is a
list of numbers in 1/250 degree: longitude and latitude of its first point, then the steps to each next one.
"""
import json, math, sys
from collections import defaultdict
from pathlib import Path

PER_DEGREE = 250
TOLERANCE = .006


def lines(folder, name, keep=lambda properties: True):
    for feature in json.loads((folder / f'ne_10m_{name}.geojson').read_text())['features']:
        shape = feature['geometry']
        if shape and keep(feature['properties']):
            parts = shape['coordinates']
            if shape['type'] == 'MultiPolygon':
                parts = [ring for polygon in parts for ring in polygon]
            elif shape['type'] == 'LineString':
                parts = [parts]
            for part in parts:
                yield [(x, y) for x, y, *_ in part]


def box(line):
    return min(x for x, _ in line), min(y for _, y in line), max(x for x, _ in line), max(y for _, y in line)


def missing(islands, land):
    """The islands that are not among the land as well: drawn twice, one would become a hole."""
    small = [one for one in map(box, land) if one[2] - one[0] < 1]
    for island in islands:
        a = box(island)
        size = (a[2] - a[0]) * (a[3] - a[1])
        if not any(max(0, min(a[2], b[2]) - max(a[0], b[0])) * max(0, min(a[3], b[3]) - max(a[1], b[1])) > size * .3 for b in small):
            yield island


def joined(pieces):
    """Borders come in short pieces. Two that meet where no third one does become one."""
    pieces = [piece for piece in pieces if len(piece) > 1]
    at = defaultdict(set)
    for number, piece in enumerate(pieces):
        at[piece[0]].add(number)
        at[piece[-1]].add(number)
    for point in list(at):
        if len(at[point]) != 2:
            continue
        first, second = sorted(at[point])
        a, b = pieces[first], pieces[second]
        if a[0] == point:
            a = a[::-1]
        if b[-1] == point:
            b = b[::-1]
        if a[-1] != point or b[0] != point:
            continue
        pieces[first], pieces[second] = a + b[1:], None
        at[b[-1]].discard(second)
        at[b[-1]].add(first)
        at[point] = set()
    return [piece for piece in pieces if piece]


def simpler(points):
    """Douglas and Peucker: leaves out what lies closer than TOLERANCE to the line without it."""
    keep = [False] * len(points)
    keep[0] = keep[-1] = True
    open_parts = [(0, len(points) - 1)]
    while open_parts:
        first, last = open_parts.pop()
        (ax, ay), (bx, by) = points[first], points[last]
        narrow = math.cos(math.radians((ay + by) / 2))
        dx, dy = (bx - ax) * narrow, by - ay
        length, farthest, where = dx * dx + dy * dy, TOLERANCE ** 2, None
        for number in range(first + 1, last):
            x, y = (points[number][0] - ax) * narrow, points[number][1] - ay
            along = max(0, min(1, (x * dx + y * dy) / length)) if length else 0
            off = (x - along * dx) ** 2 + (y - along * dy) ** 2
            if off > farthest:
                farthest, where = off, number
        if where:
            keep[where] = True
            open_parts += [(first, where), (where, last)]
    return [point for point, kept in zip(points, keep) if kept]


def packed(all_lines, least):
    out = []
    for line in all_lines:
        whole = [(round(x * PER_DEGREE), round(y * PER_DEGREE)) for x, y in simpler(line)]
        whole = [point for number, point in enumerate(whole) if not number or point != whole[number - 1]]
        if len(whole) < least:
            continue
        steps = [*whole[0]]
        for (ax, ay), (bx, by) in zip(whole, whole[1:]):
            steps += [bx - ax, by - ay]
        out.append(steps)
    # What is near each other in the file packs better, and long lines are drawn first.
    return sorted(out, key=len, reverse=True)


def main(folder):
    folder = Path(folder)
    borders = list(lines(folder, 'admin_0_boundary_lines_land'))
    land = list(lines(folder, 'land'))
    result = {
        'source': 'Natural Earth 5.1.2, public domain',
        'per_degree': PER_DEGREE,
        'land': packed([*land, *missing(lines(folder, 'minor_islands'), land)], 4),
        'lakes': packed(lines(folder, 'lakes', lambda lake: lake['scalerank'] <= 4), 4),
        'borders': packed(joined(borders), 2),
    }
    target = Path(__file__).resolve().parent.parent / 'web/world-map-r300.json'
    target.write_text(json.dumps(result, separators=(',', ':')) + '\n')
    print({name: (len(value), sum(map(len, value)) // 2) for name, value in result.items() if isinstance(value, list)}, target.stat().st_size, 'bytes')


main(*sys.argv[1:])
