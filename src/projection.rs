//! d3-compatible Albers USA composite projection (lower 48 + Alaska + Hawaii insets).
//! Defaults reproduce the familiar 975x610 us-atlas frame.

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug)]
pub struct Conic {
    n: f64,
    c: f64,
    r0: f64,
    rotate: f64, // radians added to longitude
    k: f64,
    dx: f64,
    dy: f64,
}

impl Conic {
    /// `parallels`, `center` in degrees; `rotate` is the d3 rotate[0] in degrees.
    fn new(parallels: (f64, f64), rotate: f64, center: (f64, f64), k: f64, tx: f64, ty: f64) -> Self {
        let sy0 = parallels.0.to_radians().sin();
        let n = (sy0 + parallels.1.to_radians().sin()) / 2.0;
        let c = 1.0 + sy0 * (2.0 * n - sy0);
        let r0 = c.sqrt() / n;
        let mut p = Self { n, c, r0, rotate: rotate.to_radians(), k, dx: 0.0, dy: 0.0 };
        // d3 recenters so that `center` lands on `translate` (center is NOT rotated).
        let (cx, cy) = p.raw(center.0.to_radians(), center.1.to_radians());
        p.dx = tx - k * cx;
        p.dy = ty + k * cy;
        p
    }

    fn raw(&self, lambda: f64, phi: f64) -> (f64, f64) {
        let r = (self.c - 2.0 * self.n * phi.sin()).sqrt() / self.n;
        let l = lambda * self.n;
        (r * l.sin(), self.r0 - r * l.cos())
    }

    pub fn project(&self, lon: f64, lat: f64) -> (f64, f64) {
        let mut lambda = lon.to_radians() + self.rotate;
        // normalize to [-pi, pi]
        while lambda > PI {
            lambda -= 2.0 * PI;
        }
        while lambda < -PI {
            lambda += 2.0 * PI;
        }
        let (x, y) = self.raw(lambda, lat.to_radians());
        (self.dx + self.k * x, self.dy - self.k * y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    Lower48,
    Alaska,
    Hawaii,
}

impl Region {
    /// Pick the inset from a state FIPS code (as a string like "02").
    pub fn from_state_fips(fips: &str) -> Region {
        match fips {
            "02" => Region::Alaska,
            "15" => Region::Hawaii,
            _ => Region::Lower48,
        }
    }

    /// Pick the inset from a coordinate.
    pub fn from_lon_lat(lon: f64, lat: f64) -> Region {
        if lat > 50.0 && (lon < -125.0 || lon > 0.0) {
            Region::Alaska
        } else if lat < 25.0 && lon < -150.0 {
            Region::Hawaii
        } else {
            Region::Lower48
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AlbersUsa {
    lower48: Conic,
    alaska: Conic,
    hawaii: Conic,
    pub width: f64,
    pub height: f64,
}

impl AlbersUsa {
    /// Standard us-atlas frame: 975x610, scale 1300, translate (487.5, 305).
    pub fn standard() -> Self {
        Self::new(1300.0, 487.5, 305.0, 975.0, 610.0)
    }

    pub fn new(k: f64, tx: f64, ty: f64, width: f64, height: f64) -> Self {
        Self {
            lower48: Conic::new((29.5, 45.5), 96.0, (-0.6, 38.7), k, tx, ty),
            alaska: Conic::new((55.0, 65.0), 154.0, (-2.0, 58.5), k * 0.35, tx - 0.307 * k, ty + 0.201 * k),
            hawaii: Conic::new((8.0, 18.0), 157.0, (-3.0, 19.9), k, tx - 0.205 * k, ty + 0.212 * k),
            width,
            height,
        }
    }

    pub fn project_in(&self, region: Region, lon: f64, lat: f64) -> (f64, f64) {
        match region {
            Region::Lower48 => self.lower48.project(lon, lat),
            Region::Alaska => self.alaska.project(lon, lat),
            Region::Hawaii => self.hawaii.project(lon, lat),
        }
    }

    pub fn project(&self, lon: f64, lat: f64) -> (f64, f64) {
        self.project_in(Region::from_lon_lat(lon, lat), lon, lat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dc_lands_on_the_east_coast() {
        let p = AlbersUsa::standard();
        let (x, y) = p.project(-77.0369, 38.9072);
        assert!(x > 800.0 && x < 900.0, "x={x}");
        assert!(y > 200.0 && y < 280.0, "y={y}");
    }

    #[test]
    fn insets_sit_bottom_left() {
        let p = AlbersUsa::standard();
        let (ax, ay) = p.project(-149.9, 61.2); // Anchorage
        assert!(ax < 200.0 && ay > 450.0, "anchorage {ax},{ay}");
        let (hx, hy) = p.project(-157.8, 21.3); // Honolulu
        assert!(hx > 200.0 && hx < 400.0 && hy > 500.0, "honolulu {hx},{hy}");
    }
}
