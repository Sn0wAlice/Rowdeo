//! Shapes and points, from the texts that databases write them in, for the page to draw. Drivers
//! say which of these forms a type has. X is always the longitude, when there is one.

use std::fmt::Write;

use serde::Serialize;

use crate::{Error, Result};

/// More would be slow to draw, and nothing could be told apart.
const MAX_POINTS: usize = 100_000;
/// Collections inside collections.
const MAX_DEPTH: usize = 16;
/// The usual systems in degrees: WGS 84, ETRS89, NAD83, NAD27, RGF93, GDA94, GDA2020, SIRGAS 2000,
/// JGD2000, JGD2011, CGCS2000, ED50, OSGB36, NAD83(CSRS), NZGD2000, Hartebeesthoek94. Some others
/// that look like them are in grads or in metres, so an unknown one is never taken for degrees.
const DEGREES: [i64; 20] = [
    4326, 4979, 4258, 4937, 4269, 4267, 4171, 4283, 7844, 4674, 4612, 6668, 4490, 4230, 4277, 4617,
    4167, 4148, 4759, 6318,
];

type Point = [f64; 2];

#[derive(Debug, Clone, PartialEq)]
enum Geometry {
    Point(Option<Point>),
    Line(Vec<Point>),
    Polygon(Vec<Vec<Point>>),
    /// The name of the collection comes first.
    Many(&'static str, Vec<Geometry>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Point,
    Line,
    Polygon,
}

/// Something to draw. A polygon has one line for its outside, then one for each hole.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Shape {
    kind: Kind,
    lines: Vec<Vec<Point>>,
}

impl Shape {
    /// A polygon on a globe whose lines turn clockwise, its holes left out of the count.
    fn is_inside_out(&self) -> bool {
        let edges = self.lines.iter().flat_map(|line| line.windows(2));
        // Across the 180th meridian too.
        let area = |ends: &[Point]| {
            let across = (ends[1][0] - ends[0][0] + 540.0).rem_euclid(360.0) - 180.0;
            across * f64::midpoint(ends[0][1], ends[1][1])
        };
        self.kind == Kind::Polygon && edges.map(area).sum::<f64>() > 0.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Place {
    /// The same in WKT, which most tools read.
    pub text: String,
    shapes: Vec<Shape>,
    /// X is a longitude and y a latitude.
    pub degrees: bool,
    /// On a globe, where a line may cross the 180th meridian.
    round: bool,
    /// Its system of coordinates, when it says one.
    system: Option<String>,
    /// It also has heights or measures, left out here.
    more: bool,
}

fn unreadable() -> Error {
    Error::Unsupported("This value cannot be read as a shape.".into())
}

fn curves() -> Error {
    Error::Unsupported("This shape has curves, which Rowdeo cannot draw.".into())
}

impl Place {
    fn new(geometry: &Geometry, srid: Option<i64>, more: bool) -> Result<Self> {
        let mut shapes = vec![];
        flatten(geometry, &mut shapes);
        let points = || shapes.iter().flat_map(|shape| shape.lines.iter().flatten());
        let count = points().count();
        if count > MAX_POINTS {
            return Err(Error::Unsupported(format!(
                "This shape has {count} points, too many to draw."
            )));
        }
        if points().flatten().any(|number| !number.is_finite()) {
            return Err(unreadable());
        }
        let mut text = String::new();
        write_wkt(&mut text, geometry);
        let srid = srid.filter(|srid| *srid > 0);
        Ok(Self {
            text,
            shapes,
            degrees: srid.is_some_and(|srid| DEGREES.contains(&srid)),
            round: false,
            system: srid.map(|srid| format!("SRID {srid}")),
            more,
        })
    }

    /// Of a type that names the system of its values.
    #[must_use]
    pub fn in_system(self, name: &str) -> Self {
        // It may be a whole definition.
        let short = name.len() <= 40;
        Self {
            degrees: name == "OGC:CRS84",
            system: Some(if short { name } else { "a system of its own" }.to_owned()),
            ..self
        }
    }

    /// Of a type that only holds longitudes and latitudes.
    #[must_use]
    pub fn on_globe(self) -> Self {
        Self {
            degrees: true,
            round: true,
            ..self
        }
    }

    /// WKB in hexadecimal, with the SRID that PostGIS adds to it.
    pub fn from_wkb(text: &str) -> Result<Self> {
        let bytes = unhex(text)?;
        Self::read_wkb(&bytes, None)
    }

    /// WKB in hexadecimal after four bytes for the SRID, as MySQL stores it.
    pub fn from_srid_wkb(text: &str) -> Result<Self> {
        let bytes = unhex(text)?;
        let (srid, bytes) = bytes.split_first_chunk().ok_or_else(unreadable)?;
        Self::read_wkb(bytes, Some(u32::from_le_bytes(*srid).into()))
    }

    fn read_wkb(bytes: &[u8], srid: Option<i64>) -> Result<Self> {
        let mut reader = Wkb {
            bytes: Bytes {
                left: bytes,
                big: false,
            },
            srid,
            more: false,
        };
        let geometry = reader.geometry(0)?;
        if !reader.bytes.left.is_empty() {
            return Err(unreadable());
        }
        Self::new(&geometry, reader.srid, reader.more)
    }

    /// What SQL Server stores, in hexadecimal. `geography` has the latitude first.
    pub fn from_sql_server(text: &str, geography: bool) -> Result<Self> {
        let bytes = unhex(text)?;
        let (geometry, srid, more) = sql_server(&bytes, geography)?;
        let place = Self::new(&geometry, Some(srid), more)?;
        // The inside is on the left of the line, so the wrong way round takes the rest of the globe.
        if geography && place.shapes.iter().any(Shape::is_inside_out) {
            return Err(Error::Unsupported(
                "This shape is the whole globe except what its line surrounds: a flat grid cannot show it."
                    .into(),
            ));
        }
        Ok(place)
    }

    pub fn from_wkt(text: &str) -> Result<Self> {
        let mut reader = Wkt {
            left: text,
            more: false,
        };
        let geometry = reader.geometry(0)?;
        if !reader.left.trim().is_empty() {
            return Err(unreadable());
        }
        Self::new(&geometry, None, reader.more)
    }

    /// `(1,2)`.
    pub fn from_pair(text: &str) -> Result<Self> {
        match pairs(text)?[..] {
            [point] => Self::new(&Geometry::Point(Some(point)), None, false),
            _ => Err(unreadable()),
        }
    }

    /// `[(1,2),(3,4)]`, or lists of these.
    pub fn from_lines(text: &str) -> Result<Self> {
        let mut lines = lists(text)?
            .into_iter()
            .map(Geometry::Line)
            .collect::<Vec<_>>();
        let geometry = match lines.len() {
            1 => lines.remove(0),
            _ => Geometry::Many("MULTILINESTRING", lines),
        };
        Self::new(&geometry, None, false)
    }

    /// The same for rings, which end where they start even if the text does not say it. Those of
    /// several polygons are apart with `]],[[`.
    pub fn from_rings(text: &str) -> Result<Self> {
        let polygon = |text: &str| {
            let rings = lists(text)?.into_iter().map(closed).collect();
            Ok(Geometry::Polygon(rings))
        };
        let mut polygons = text
            .split("]],[[")
            .map(polygon)
            .collect::<Result<Vec<_>>>()?;
        let geometry = match polygons.len() {
            1 => polygons.remove(0),
            _ => Geometry::Many("MULTIPOLYGON", polygons),
        };
        Self::new(&geometry, None, false)
    }

    /// `(3,4),(1,2)`: two corners that face each other.
    pub fn from_box(text: &str) -> Result<Self> {
        let [[right, top], [left, bottom]] = pairs(text)?[..] else {
            return Err(unreadable());
        };
        let corners = vec![[left, bottom], [right, bottom], [right, top], [left, top]];
        Self::new(&Geometry::Polygon(vec![closed(corners)]), None, false)
    }
}

fn closed(mut ring: Vec<Point>) -> Vec<Point> {
    if let Some(&first) = ring.first()
        && ring.last() != Some(&first)
    {
        ring.push(first);
    }
    ring
}

fn flatten(geometry: &Geometry, shapes: &mut Vec<Shape>) {
    let (kind, lines) = match geometry {
        Geometry::Point(point) => (Kind::Point, vec![point.iter().copied().collect()]),
        Geometry::Line(line) => (Kind::Line, vec![line.clone()]),
        Geometry::Polygon(rings) => (Kind::Polygon, rings.clone()),
        Geometry::Many(_, parts) => {
            for part in parts {
                flatten(part, shapes);
            }
            return;
        }
    };
    if lines.iter().any(|line: &Vec<Point>| !line.is_empty()) {
        shapes.push(Shape { kind, lines });
    }
}

fn write_wkt(out: &mut String, geometry: &Geometry) {
    let name = match geometry {
        Geometry::Point(_) => "POINT",
        Geometry::Line(_) => "LINESTRING",
        Geometry::Polygon(_) => "POLYGON",
        Geometry::Many(name, _) => name,
    };
    out.push_str(name);
    out.push(' ');
    write_inside(out, geometry);
}

fn write_inside(out: &mut String, geometry: &Geometry) {
    let point = |out: &mut String, [x, y]: &Point| {
        write!(out, "{x} {y}").expect("writing to a String cannot fail");
    };
    match geometry {
        Geometry::Point(at) => write_list(out, at.as_slice(), point),
        Geometry::Line(line) => write_list(out, line, point),
        Geometry::Polygon(rings) => {
            write_list(out, rings, |out, ring| write_list(out, ring, point));
        }
        Geometry::Many("GEOMETRYCOLLECTION", parts) => write_list(out, parts, write_wkt),
        Geometry::Many(_, parts) => write_list(out, parts, write_inside),
    }
}

fn write_list<T>(out: &mut String, items: &[T], mut item: impl FnMut(&mut String, &T)) {
    if items.is_empty() {
        out.push_str("EMPTY");
        return;
    }
    out.push('(');
    for (i, value) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        item(out, value);
    }
    out.push(')');
}

/// With or without `0x`.
fn unhex(text: &str) -> Result<Vec<u8>> {
    let digits = text.strip_prefix("0x").unwrap_or(text).as_bytes();
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let (bytes, rest) = digits.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(unreadable());
    }
    let byte = |[high, low]: &[u8; 2]| u8::try_from(digit(*high)? * 16 + digit(*low)?).ok();
    let bytes: Option<Vec<u8>> = bytes.iter().map(byte).collect();
    bytes.ok_or_else(unreadable)
}

struct Bytes<'a> {
    left: &'a [u8],
    /// The high byte of a number comes first.
    big: bool,
}

impl Bytes<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (taken, left) = self.left.split_first_chunk().ok_or_else(unreadable)?;
        self.left = left;
        let mut taken: [u8; N] = *taken;
        if self.big {
            taken.reverse();
        }
        Ok(taken)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take::<1>()?[0])
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take()?))
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take()?))
    }

    fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_le_bytes(self.take()?))
    }

    /// How many things of `size` bytes or more come next. A wrong number must not take memory.
    fn count(&mut self, size: usize) -> Result<usize> {
        let count = self.u32()? as usize;
        if count > self.left.len() / size {
            return Err(unreadable());
        }
        Ok(count)
    }
}

struct Wkb<'a> {
    bytes: Bytes<'a>,
    srid: Option<i64>,
    more: bool,
}

impl Wkb<'_> {
    fn geometry(&mut self, depth: usize) -> Result<Geometry> {
        if depth > MAX_DEPTH {
            return Err(unreadable());
        }
        self.bytes.big = self.bytes.u8()? == 0;
        let code = self.bytes.u32()?;
        // PostGIS sets a bit for each thing it adds, the standard adds thousands.
        let (flags, code) = (code >> 29, code & 0x1fff_ffff);
        if flags & 1 != 0 {
            self.srid = Some(self.bytes.i32()?.into());
        }
        let extra = match code / 1000 {
            0 => (flags >> 1 & 1) + (flags >> 2),
            1 | 2 => 1,
            3 => 2,
            _ => return Err(unreadable()),
        };
        self.more |= extra > 0;
        let name = match code % 1000 {
            1 => {
                let point = self.point(extra)?;
                // An empty point has no other way to say it.
                return Ok(Geometry::Point((!point[0].is_nan()).then_some(point)));
            }
            2 => return Ok(Geometry::Line(self.line(extra)?)),
            3 => {
                let rings = 0..self.bytes.count(4)?;
                let rings = rings.map(|_| self.line(extra)).collect::<Result<_>>()?;
                return Ok(Geometry::Polygon(rings));
            }
            4 => "MULTIPOINT",
            5 => "MULTILINESTRING",
            6 => "MULTIPOLYGON",
            7 => "GEOMETRYCOLLECTION",
            8..=14 => return Err(curves()),
            _ => return Err(unreadable()),
        };
        let parts = 0..self.bytes.count(9)?;
        let parts = parts
            .map(|_| self.geometry(depth + 1))
            .collect::<Result<_>>()?;
        Ok(Geometry::Many(name, parts))
    }

    fn line(&mut self, extra: u32) -> Result<Vec<Point>> {
        let points = 0..self.bytes.count(16)?;
        points.map(|_| self.point(extra)).collect()
    }

    fn point(&mut self, extra: u32) -> Result<Point> {
        let point = [self.bytes.f64()?, self.bytes.f64()?];
        for _ in 0..extra {
            self.bytes.f64()?;
        }
        Ok(point)
    }
}

/// The format is public: [MS-SSCLRT].
fn sql_server(bytes: &[u8], geography: bool) -> Result<(Geometry, i64, bool)> {
    const Z: u8 = 1;
    const M: u8 = 2;
    const ONE_POINT: u8 = 8;
    const ONE_LINE: u8 = 16;
    let mut bytes = Bytes {
        left: bytes,
        big: false,
    };
    let srid = i64::from(bytes.i32()?);
    if !matches!(bytes.u8()?, 1 | 2) {
        return Err(unreadable());
    }
    let has = bytes.u8()?;
    let more = has & (Z | M) != 0;
    let count = match has & (ONE_POINT | ONE_LINE) {
        0 => bytes.count(16)?,
        ONE_POINT => 1,
        _ => 2,
    };
    let mut points = Vec::with_capacity(count);
    for _ in 0..count {
        let (first, second) = (bytes.f64()?, bytes.f64()?);
        points.push(if geography {
            [second, first]
        } else {
            [first, second]
        });
    }
    // The heights and the measures come after all the points.
    for _ in 0..count * (usize::from(has & Z != 0) + usize::from(has & M != 0)) {
        bytes.f64()?;
    }
    if has & ONE_POINT != 0 {
        return Ok((Geometry::Point(points.first().copied()), srid, more));
    }
    if has & ONE_LINE != 0 {
        return Ok((Geometry::Line(points), srid, more));
    }
    let mut figures = vec![];
    for _ in 0..bytes.count(5)? {
        bytes.u8()?;
        figures.push(usize::try_from(bytes.i32()?).map_err(|_| unreadable())?);
    }
    // Where the last one ends.
    figures.push(points.len());
    let figures: Option<Vec<&[Point]>> = figures
        .windows(2)
        .map(|ends| points.get(ends[0]..ends[1]))
        .collect();
    let figures = figures.ok_or_else(unreadable)?;

    let mut shapes = vec![];
    for at in 0..bytes.count(9)? {
        // Those of an empty shape are -1, like the parent of the first one.
        let (parent, figure) = (bytes.i32()?, bytes.i32()?);
        let parent = usize::try_from(parent).ok();
        if (at == 0) != parent.is_none() || parent.is_some_and(|parent| parent >= at) {
            return Err(unreadable());
        }
        shapes.push((parent, usize::try_from(figure).ok(), bytes.u8()?));
    }
    // From the last one: the children of a shape are after it, and so are the figures that follow.
    let mut made: Vec<Vec<Geometry>> = vec![vec![]; shapes.len()];
    let mut end = figures.len();
    for (at, &(parent, figure, kind)) in shapes.iter().enumerate().rev() {
        let mut own = &figures[..0];
        if let Some(figure) = figure {
            own = figures.get(figure..end).ok_or_else(unreadable)?;
            end = figure;
        }
        let mut parts = std::mem::take(&mut made[at]);
        parts.reverse();
        let first = own.first().copied().unwrap_or_default();
        let geometry = match kind {
            1 => Geometry::Point(first.first().copied()),
            2 => Geometry::Line(first.to_vec()),
            3 => Geometry::Polygon(own.iter().map(|ring| ring.to_vec()).collect()),
            4 => Geometry::Many("MULTIPOINT", parts),
            5 => Geometry::Many("MULTILINESTRING", parts),
            6 => Geometry::Many("MULTIPOLYGON", parts),
            7 => Geometry::Many("GEOMETRYCOLLECTION", parts),
            8..=10 => return Err(curves()),
            11 => {
                return Err(Error::Unsupported(
                    "This shape is the whole globe: there is nothing to draw.".into(),
                ));
            }
            _ => return Err(unreadable()),
        };
        match parent {
            Some(parent) => made[parent].push(geometry),
            None => return Ok((geometry, srid, more)),
        }
    }
    Err(unreadable())
}

struct Wkt<'a> {
    left: &'a str,
    more: bool,
}

impl<'a> Wkt<'a> {
    fn eat(&mut self, sign: char) -> bool {
        let left = self.left.trim_start().strip_prefix(sign);
        self.left = left.unwrap_or(self.left);
        left.is_some()
    }

    fn word(&mut self) -> &'a str {
        let text = self.left.trim_start();
        let end = text
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(text.len());
        let (word, left) = text.split_at(end);
        self.left = left;
        word
    }

    /// What is between brackets, or `EMPTY`.
    fn list<T>(&mut self, mut item: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        if !self.eat('(') {
            return match self.word() {
                word if word.eq_ignore_ascii_case("EMPTY") => Ok(vec![]),
                _ => Err(unreadable()),
            };
        }
        let mut items = vec![item(self)?];
        while self.eat(',') {
            items.push(item(self)?);
        }
        if self.eat(')') {
            Ok(items)
        } else {
            Err(unreadable())
        }
    }

    fn geometry(&mut self, depth: usize) -> Result<Geometry> {
        if depth > MAX_DEPTH {
            return Err(unreadable());
        }
        let name = self.word().to_ascii_uppercase();
        let after = self.left;
        if !matches!(&*self.word().to_ascii_uppercase(), "Z" | "M" | "ZM") {
            self.left = after;
        }
        let line = |this: &mut Self| this.list(Self::point);
        let polygon = |this: &mut Self| Ok(Geometry::Polygon(this.list(line)?));
        match &*name {
            "POINT" => Ok(Geometry::Point(line(self)?.first().copied())),
            "LINESTRING" => Ok(Geometry::Line(line(self)?)),
            "POLYGON" => polygon(self),
            "MULTIPOINT" => {
                // Each one may be in brackets or not.
                let point = |this: &mut Self| {
                    if this.left.trim_start().starts_with(['(', 'E', 'e']) {
                        Ok(Geometry::Point(line(this)?.first().copied()))
                    } else {
                        Ok(Geometry::Point(Some(this.point()?)))
                    }
                };
                Ok(Geometry::Many("MULTIPOINT", self.list(point)?))
            }
            "MULTILINESTRING" => {
                let lines = self.list(|this| Ok(Geometry::Line(line(this)?)))?;
                Ok(Geometry::Many("MULTILINESTRING", lines))
            }
            "MULTIPOLYGON" => Ok(Geometry::Many("MULTIPOLYGON", self.list(polygon)?)),
            "GEOMETRYCOLLECTION" => {
                let parts = self.list(|this| this.geometry(depth + 1))?;
                Ok(Geometry::Many("GEOMETRYCOLLECTION", parts))
            }
            name if name.contains("CURVE") || name.contains("CIRCULAR") => Err(curves()),
            _ => Err(unreadable()),
        }
    }

    fn point(&mut self) -> Result<Point> {
        let end = self.left.find([',', ')']).ok_or_else(unreadable)?;
        let (numbers, left) = self.left.split_at(end);
        self.left = left;
        let numbers: Result<Vec<f64>> = numbers.split_whitespace().map(number).collect();
        match numbers?[..] {
            [x, y] => Ok([x, y]),
            [x, y, _] | [x, y, _, _] => {
                self.more = true;
                Ok([x, y])
            }
            _ => Err(unreadable()),
        }
    }
}

fn number(text: &str) -> Result<f64> {
    text.trim().parse().map_err(|_| unreadable())
}

/// Every `(x,y)` of a text, whatever is around them.
fn pairs(text: &str) -> Result<Vec<Point>> {
    let numbers = text
        .split(['(', ')', '[', ']', ','])
        .filter(|part| !part.trim().is_empty());
    let numbers = numbers.map(number).collect::<Result<Vec<_>>>()?;
    let (points, rest) = numbers.as_chunks::<2>();
    if points.is_empty() || !rest.is_empty() {
        return Err(unreadable());
    }
    Ok(points.to_vec())
}

/// The points of each `[…]` that has no other one inside.
fn lists(text: &str) -> Result<Vec<Vec<Point>>> {
    let parts = text.split(']').filter(|part| part.contains('('));
    let lists = parts.map(pairs).collect::<Result<Vec<_>>>()?;
    // An empty one is nothing to draw, but not an error.
    if lists.is_empty() && text.contains(|c: char| !"[], ".contains(c)) {
        return Err(unreadable());
    }
    Ok(lists)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(place: Result<Place>) -> String {
        match place {
            Ok(place) => place.text,
            Err(error) => error.to_string(),
        }
    }

    // As the servers wrote them.
    const COLLECTION: &str = "0x110F0000010406000000000000000000F03F000000000000004000000000000000000000000000000000000000000000F03F000000000000F03F00000000000000400000000000000000000000000000144000000000000014400000000000001840000000000000184004000000010000000001010000000104000000010500000007000000FFFFFFFF000000000700000000000000000100000000010000000200000000020000000403000000020000000103000000030000000100000000FFFFFFFF01";
    const HOLES: &str = "0x0000000001000C00000000000000000000000000000000000000000000000000104000000000000000000000000000001040000000000000104000000000000000000000000000000000000000000000F03F000000000000F03F0000000000000040000000000000F03F00000000000000400000000000000040000000000000F03F000000000000F03F000000000000224000000000000022400000000000002440000000000000224000000000000024400000000000002440000000000000224000000000000022400300000002000000000004000000020800000003000000FFFFFFFF0000000006000000000000000003000000000200000003";

    #[test]
    fn reads_what_sql_server_stores() {
        let paris = Place::from_sql_server("0xE6100000010CCDCCCCCCCC6C4840CDCCCCCCCCCC0240", true);
        let paris = paris.unwrap();
        assert_eq!(
            (&*paris.text, paris.system.as_deref(), paris.degrees),
            ("POINT (2.35 48.85)", Some("SRID 4326"), true)
        );
        let read = |value| text(Place::from_sql_server(value, false));
        assert_eq!(
            read(COLLECTION),
            "GEOMETRYCOLLECTION (POINT (1 2), LINESTRING (0 0, 1 1, 2 0), \
             MULTIPOINT ((5 5), (6 6)), POINT EMPTY)"
        );
        assert_eq!(
            read(HOLES),
            "MULTIPOLYGON (((0 0, 4 0, 4 4, 0 0), (1 1, 2 1, 2 2, 1 1)), ((9 9, 10 9, 10 10, 9 9)))"
        );
        let heights = "0x00000000011500000000000000000000000000000000000000000000F03F000000000000F03F0000000000001C400000000000002040";
        let heights = Place::from_sql_server(heights, false).unwrap();
        assert_eq!(
            (&*heights.text, heights.more, heights.system.clone()),
            ("LINESTRING (0 0, 1 1)", true, None)
        );
        assert_eq!(
            read("0xE61000000104000000000000000001000000FFFFFFFFFFFFFFFF01"),
            "POINT EMPTY"
        );
        let around = Shape {
            kind: Kind::Polygon,
            lines: vec![vec![
                [179.0, 0.0],
                [-179.0, 0.0],
                [-179.0, 2.0],
                [179.0, 0.0],
            ]],
        };
        assert!(!around.is_inside_out());
        let mut other = around.clone();
        other.lines[0].reverse();
        assert!(other.is_inside_out());
        let curve = "0x0000000002040300000000000000000000000000000000000000000000000000F03F000000000000F03F0000000000000040000000000000000001000000020000000001000000FFFFFFFF0000000008";
        assert!(read(curve).contains("curves"));
    }

    #[test]
    fn reads_wkb() {
        let mysql = Place::from_srid_wkb("0xE61000000101000000CDCCCCCCCCCC0240CDCCCCCCCC6C4840");
        assert_eq!(text(mysql.clone()), "POINT (2.35 48.85)");
        assert!(mysql.unwrap().degrees);
        // PostGIS: a point with a SRID, the same in the other order, then with a height.
        for value in [
            "0101000020E6100000CDCCCCCCCCCC0240CDCCCCCCCC6C4840",
            "0020000001000010E64002CCCCCCCCCCCD40486CCCCCCCCCCD",
            "01010000A0E6100000CDCCCCCCCCCC0240CDCCCCCCCC6C48400000000000000840",
        ] {
            let place = Place::from_wkb(value).unwrap();
            assert_eq!(
                (&*place.text, place.system.as_deref()),
                ("POINT (2.35 48.85)", Some("SRID 4326"))
            );
        }
        let empty = "0101000000000000000000F87F000000000000F87F";
        assert_eq!(text(Place::from_wkb(empty)), "POINT EMPTY");
        let metres = "0x110F00000103000000010000000400000000000000000000000000000000000000000000000000104000000000000000000000000000001040000000000000104000000000000000000000000000000000";
        let metres = Place::from_srid_wkb(metres).unwrap();
        assert_eq!(
            (metres.system.as_deref(), metres.degrees),
            (Some("SRID 3857"), false)
        );
    }

    #[test]
    fn reads_texts() {
        for same in [
            "POINT (1 2)",
            "GEOMETRYCOLLECTION (POINT (1 2), LINESTRING EMPTY)",
            "POLYGON ((0 0, 1 1, 1 0, 0 0))",
            "MULTIPOLYGON (((0 0, 1 1, 1 0, 0 0)), EMPTY)",
            "MULTIPOINT ((1 2), (3 4))",
        ] {
            assert_eq!(text(Place::from_wkt(same)), same);
        }
        assert_eq!(
            text(Place::from_wkt("multipoint(1 2,3 4)")),
            "MULTIPOINT ((1 2), (3 4))"
        );
        assert_eq!(text(Place::from_wkt("POINT Z (1 2 3)")), "POINT (1 2)");
        assert_eq!(text(Place::from_pair("(1.5,-2e-3)")), "POINT (1.5 -0.002)");
        assert_eq!(
            text(Place::from_lines("[(0,0),(1,1)]")),
            "LINESTRING (0 0, 1 1)"
        );
        assert_eq!(
            text(Place::from_lines("[[(0,0),(1,1)],[(3,3),(4,4)]]")),
            "MULTILINESTRING ((0 0, 1 1), (3 3, 4 4))"
        );
        assert_eq!(
            text(Place::from_rings(
                "[[(0,0),(4,0),(4,4)],[(1,1),(2,1),(2,2)]]"
            )),
            "POLYGON ((0 0, 4 0, 4 4, 0 0), (1 1, 2 1, 2 2, 1 1))"
        );
        assert_eq!(
            text(Place::from_rings(
                "[[[(0,0),(4,0),(4,4)]],[[(9,9),(10,9),(10,10)]]]"
            )),
            "MULTIPOLYGON (((0 0, 4 0, 4 4, 0 0)), ((9 9, 10 9, 10 10, 9 9)))"
        );
        assert_eq!(
            text(Place::from_box("(2,1),(0,0)")),
            "POLYGON ((0 0, 2 0, 2 1, 0 1, 0 0))"
        );
        assert!(Place::from_lines("[]").unwrap().shapes.is_empty());
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        let refused = |place: Result<Place>| assert!(place.is_err(), "{place:?}");
        for value in [
            "",
            "0x",
            "zz",
            "0101",
            "0x0",
            "é",
            "0101000000CDCCCCCCCCCC0240CDCCCCCCCC6C484000",
        ] {
            refused(Place::from_wkb(value));
            refused(Place::from_srid_wkb(value));
            refused(Place::from_sql_server(value, false));
            refused(Place::from_wkt(value));
            refused(Place::from_pair(value));
            refused(Place::from_rings(value).and_then(|_| Place::from_pair(value)));
        }
        // Counts that lie, at every length.
        let bytes = unhex(HOLES).unwrap();
        for end in 0..bytes.len() {
            assert!(sql_server(&bytes[..end], false).is_err(), "{end}");
        }
        for at in 0..bytes.len() {
            let mut wrong = bytes.clone();
            wrong[at] = 0xff;
            let _ = sql_server(&wrong, false);
        }
        refused(Place::from_wkb("0102000000FFFFFFFF"));
        refused(Place::from_wkt(&"GEOMETRYCOLLECTION(".repeat(1000)));
        refused(Place::from_wkt("POINT (1 2) x"));
        refused(Place::from_wkt("POINT (NaN 2)"));
        refused(Place::from_pair("(1,Infinity)"));
        refused(Place::from_wkb(&format!(
            "01{}",
            "0700000001000000 01".replace(' ', "").repeat(40)
        )));
        let long = format!("LINESTRING ({}0 0)", "1 1,".repeat(MAX_POINTS));
        assert!(text(Place::from_wkt(&long)).contains("too many"));
    }
}
