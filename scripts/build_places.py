#!/usr/bin/env python3
"""Makes rust/src/places.tsv.gz, the cities that photos are sorted by.

    curl -O https://download.geonames.org/export/dump/cities15000.zip
    curl -O https://download.geonames.org/export/dump/alternateNamesV2.zip
    python3 scripts/build_places.py cities15000.zip alternateNamesV2.zip

The data is from GeoNames (https://www.geonames.org), licensed under CC BY 4.0. One line for each city, by
number: number, latitude, longitude, people, country, English name, Korean name (empty when there is none).
"""
import gzip, io, re, sys, zipfile
from collections import Counter
from pathlib import Path

# Parts of a city and places nobody lives in any more: a photo belongs to the city.
LEFT_OUT = {'PPLX', 'PPLH', 'PPLQ', 'PPLW', 'PPLCH'}

# GeoNames still has these under a name from before 1945 or in another spelling.
OLD_NAMES = {
    '1832257': ('Yeongwol', '영월'), '1832617': ('Yeongcheon', '영천'), '1833105': ('Wonju', '원주'),
    '1834885': ('Dangjin', '당진'), '1835515': ('Taebaek', '태백'), '1838722': ('Buan', '부안'),
    '1840179': ('Goseong', '고성'), '1840379': ('Namwon', '남원'), '1840862': ('Munsan', '문산'),
    '1840982': ('Muan', '무안'), '1841775': ('Gwangyang', '광양'), '1841976': ('Gurye', '구례'),
    '1842016': ('Gunwi', '군위'), '1842153': ('Geumsan', '금산'), '1842754': ('Geoje', '거제'),
    '1842800': ('Goesan', '괴산'), '1842859': ('Gochang', '고창'), '1842939': ('Gimje', '김제'),
    '1844191': ('Hongcheon', '홍천'), '1844308': ('Hayang', '하양'), '1844954': ('Jeungpyeong', '증평'),
    '1846095': ('Jincheon', '진천'), '1846355': ('Jangsu', '장수'), '1886598': ('Yeonmu', '연무'),
    '1896953': ('Bubal', '부발'), '1897118': ('Hwado', '화도'),
    '6621166': ('Seogwipo', '서귀포'),
}
# Parts of Jeju, Geoje, Iksan, Busan, Daegu, Yangsan and Changwon that are listed as cities of their own.
PARTS = {'1842966', '1912205', '1925936', '1925943', '6194195', '1833332', '1840413', '1846852', '1847050', '1882056', '6198579'}


def lines(archive, name):
    with zipfile.ZipFile(archive) as pack, pack.open(name) as file:
        for line in io.TextIOWrapper(file, 'utf-8', newline='\n'):
            yield line.rstrip('\n').split('\t')


def main(cities, alternates):
    rows = {row[0]: row for row in lines(cities, 'cities15000.txt') if row[7] not in LEFT_OUT and row[0] not in PARTS}
    names = {}
    for row in lines(alternates, 'alternateNamesV2.txt'):
        number, city, language, name, preferred, short, colloquial, historic = row[:8]
        if city not in rows or language not in ('en', 'ko') or colloquial == '1' or historic == '1':
            continue
        if language == 'ko' and not any('가' <= letter <= '힣' for letter in name):
            continue
        # What GeoNames prefers; then its short form, then whichever was there first.
        rank = (preferred != '1', short != '1', len(name) if language == 'ko' else 0, int(number))
        known = names.get((city, language))
        if known is None or rank < known[0]:
            names[city, language] = (rank, name.strip())
    # Without "si", "gun" and "gwangyeoksi", unless two cities would then have the same name.
    short = {city: re.sub(r'(?<=..)(특별자치시|특별시|광역시|시|군)$|\s시$', '', name).strip() for (city, language), (_, name) in names.items() if language == 'ko'}
    twice = {name for name, times in Counter(short[city] for city in short if rows[city][8] == 'KR').items() if times > 1}
    out = []
    for city, row in sorted(rows.items(), key=lambda item: int(item[0])):
        english = names.get((city, 'en'), (0, row[1]))[1]
        korean = names.get((city, 'ko'), (0, ''))[1]
        if not (row[8] == 'KR' and short.get(city) in twice and not korean.endswith('광역시')):
            korean = short.get(city) or korean
        # Names nobody has marked as Korean are in the list of all names.
        korean = korean or next((name for name in row[3].split(',') if re.fullmatch('[가-힣]{2,8}', name)), '')
        if row[8] == 'KR':
            english = re.sub(r'(-si|[- ]gun| City| County)$', '', english)
            english, korean = OLD_NAMES.get(city, (english, korean))
            korean = '통영' if korean == '충무' else korean
        assert not set('\t\n') & set(english + korean)
        out.append('\t'.join([city, f'{float(row[4]):.3f}', f'{float(row[5]):.3f}', row[14] or '0', row[8], english, korean]))
    target = Path(__file__).resolve().parent.parent / 'rust/src/places.tsv.gz'
    target.write_bytes(gzip.compress(('\n'.join(out) + '\n').encode(), 9, mtime=0))
    print(f'{len(out)} cities, {sum(line[-1] != chr(9) for line in out)} with a Korean name, {target.stat().st_size} bytes')


main(*sys.argv[1:])
