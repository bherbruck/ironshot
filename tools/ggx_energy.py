"""Generate Ironshot's unit-Fresnel, height-correlated Smith GGX energy table.

    python tools/ggx_energy.py           # regenerate (standard library only)
    python tools/ggx_energy.py --check   # verify bytes and off-grid error

The binary is 65 rows of 66 little-endian f32 values. Row i has perceptual
roughness r=i/64 and GGX slope alpha=r². Interpolate columns 0..64 at
64*sqrt(mu / (mu + alpha*(1-mu))), where mu=N·V. Column 65 is the cosine
average over outgoing directions. For a perfect mirror (alpha=0) use 1.

The warped coordinate resolves the sharp grazing dip around mu=alpha
even for the smoothest materials. Its inverse maps column j to
mu=alpha*u²/(1-u²+alpha*u²), u=j/64.
"""

import argparse
import math
import struct
from functools import lru_cache
from pathlib import Path

STEPS = 64
ROW = struct.Struct(f"<{STEPS + 2}f")
OUTPUT = Path(__file__).resolve().parents[1] / "src" / "shading" / "ggx_energy.bin"


@lru_cache(None)
def quadrature(count):
    """Gauss-Legendre nodes and weights on [0, 1]."""
    pairs = []
    for index in range(count):
        z = math.cos(math.pi * (index + 0.75) / (count + 0.5))
        for _ in range(12):
            p, q = 1.0, z
            for n in range(2, count + 1):
                p, q = q, ((2 * n - 1) * z * q - (n - 1) * p) / n
            derivative = count * (p - z * q) / (1 - z * z)
            delta = q / derivative
            if abs(delta) < 2e-16:
                break
            z -= delta
        weight = 1 / ((1 - z * z) * derivative * derivative)
        pairs.append(((1 + z) * 0.5, weight))
    return tuple(pairs)


def directional(alpha, mu, count=80):
    """Integrate D(H) G2(V,L) / (4 mu) over the incident hemisphere."""
    if mu == 0 or alpha == 0:
        return 1.0
    a2 = alpha * alpha
    b = 1 - a2
    view = math.sqrt(a2 + b * mu * mu)
    # v=N·L. The GGX peak lies at v=mu. The asinh substitution tracks
    # its width, including the O(alpha²) lobe at normal incidence. Squaring
    # x concentrates additional samples at v=0 for nearly tangent views.
    width = 2 * alpha * math.sqrt(a2 + b * (1 - mu) * (1 + mu))
    lo = math.asinh(-mu / width)
    span = math.asinh((1 - mu) / width) - lo
    total = 0.0
    for x, weight in quadrature(count):
        t = lo + span * x * x
        delta = width * math.sinh(t)
        v = mu + delta
        jacobian = 2 * x * span * width * math.cosh(t)

        # At fixed mu,v the azimuth dependence of pi*D/alpha² is
        # (1 + k/(c + d*cos(phi)))² with k=b*(mu+v)²/2,
        # c=1+mu*v-k and d²=(1-mu²)*(1-v²). Integrate analytically
        # using <1/(c+d*cos(phi))> = 1/sqrt(c²-d²) and its derivative.
        # Factor sqrt(c²-d²)=(mu+v)*s to avoid cancellation near the peak.
        s = math.sqrt(
            a2 * (a2 + b * ((1 - mu) * (1 + mu) - mu * delta)) + 0.25 * b * b * delta * delta
        )
        c = (1 - mu) * (1 + mu) - delta * (mu + 0.5 * delta) + 0.5 * a2 * (mu + v) ** 2
        q = b * (mu + v)
        azimuth = 1 + q / s + 0.25 * b * q * c / (s * s * s)
        masking = v / (v * view + mu * math.sqrt(a2 + b * v * v))
        total += weight * jacobian * a2 * azimuth * masking
    return total


def average(alpha, count=48):
    """E_avg = 2 integral_0^1 mu E(mu) dmu with mu=x²."""
    return sum(4 * w * x**3 * directional(alpha, x * x) for x, w in quadrature(count))


def cosine(alpha, u):
    return alpha * u * u / ((1 - u) * (1 + u) + alpha * u * u)


def generate():
    data = bytearray()
    for i in range(STEPS + 1):
        # r=0 is the grazing limit at fixed transformed coordinate.
        # The normal endpoint and hemispherical average are exactly 1.
        alpha = (i / STEPS) ** 2 if i else 1e-6
        row = [directional(alpha, cosine(alpha, j / STEPS)) for j in range(STEPS)]
        row.append(directional(alpha, 1.0) if i else 1.0)
        row.append(average(alpha) if i else 1.0)
        if not all(0 < e <= 1.0000001 for e in row):
            raise ValueError(f"Invalid GGX energy at row {i}")
        data += ROW.pack(*row)
    return bytes(data)


def verify(data):
    rows = list(ROW.iter_unpack(data))
    # For alpha=1 the integral becomes integral_0^1 v/(mu+v) dv.
    for j in range(1, STEPS + 1):
        mu = (j / STEPS) ** 2
        exact = 1 - mu * math.log1p(1 / mu)
        if abs(rows[-1][j] - exact) > 1e-7:
            raise ValueError(f"Analytic check failed at column {j}")
    if abs(rows[-1][-1] - 4 * (1 - math.log(2)) / 3) > 1e-7:
        raise ValueError("Analytic hemispherical average check failed")

    # Bilinear lookup on half steps, including normal and grazing views.
    largest = 0.0
    for i in range(STEPS):
        alpha = ((i + 0.5) / STEPS) ** 2
        half = [(a + b) / 2 for a, b in zip(rows[i], rows[i + 1])]
        largest = max(largest, abs(half[-1] / average(alpha, 80) - 1))
        for j in range(2 * STEPS + 1):
            u = j / (2 * STEPS)
            ref = directional(alpha, cosine(alpha, u), 128)
            value = (half[j // 2] + half[(j + 1) // 2]) / 2
            largest = max(largest, abs(value / ref - 1))
    print(f"Maximum sampled relative interpolation error: {largest:.5%}")
    if largest > 0.003:
        raise ValueError("Interpolation error exceeds 0.3%")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Verify the committed lookup table.")
    options = parser.parse_args()
    encoded = generate()
    if options.check:
        if encoded != OUTPUT.read_bytes():
            raise SystemExit(f"{OUTPUT} is stale. Run python tools/ggx_energy.py")
        verify(encoded)
    else:
        OUTPUT.write_bytes(encoded)
        print(f"Wrote {len(encoded)} bytes to {OUTPUT}")
