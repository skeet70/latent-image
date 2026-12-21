-- | A model of the webcam watching the lamp: frames at a steady nominal rate, each frame's level the lit share of its
-- exposure window, the lamp's clock offset from the camera's, and timestamps jittered off the exposure starts.
module Replacement.Witness.Camera
  ( Camera (..)
  , record
  ) where

import Data.Bits (shiftR, xor)
import Data.Word (Word64)
import Replacement.Witness.Decode (Sample (..))

data Camera = Camera
  { cameraRate :: !Double
  -- ^ Nominal frames per second.
  , cameraOffset :: !Double
  -- ^ Tick-to-frame rate offset: a lamp second lasts 1 + offset camera seconds.
  , cameraExposure :: !Double
  -- ^ Seconds.
  , cameraJitter :: !Double
  -- ^ Each timestamp is off its exposure start by a uniform draw within this many seconds either way.
  , cameraGamma :: !Double
  -- ^ A frame's level is its lit share of the exposure to the power 1 / gamma.
  , cameraSeed :: !Word64
  -- ^ Draws the first exposure's phase within a frame period and the jitter.
  }
  deriving (Eq, Show)

-- | Frames from 0.5 s before the first level change to 2 s after the last, given the lamp's level changes in lamp
-- seconds; the lamp is dark before the first change.
record :: Camera -> [(Double, Bool)] -> [Sample]
record camera levels = case (levels, reverse levels) of
  ((first, _) : _, (final, _) : _) ->
    let start = scale * first - 0.5 + phase * period
        starts = takeWhile (< scale * final + 2) [start + fromIntegral k * period | k <- [0 :: Int ..]]
     in zipWith3 (\a share u -> Sample (a + cameraJitter camera * (2 * u - 1)) (share ** (1 / cameraGamma camera))) starts (exposed False changes starts) jitters
  _ -> []
  where
    scale = 1 + cameraOffset camera
    period = 1 / cameraRate camera
    changes = [(scale * t, l) | (t, l) <- levels]
    (phase, jitters) = case uniforms (cameraSeed camera) of
      u : us -> (u, us)
      [] -> (0, [])
    exposure = cameraExposure camera
    exposed _ _ [] = []
    exposed before cs (a : as) =
      let (now, ahead) = advance before cs a
       in (if exposure > 0 then litWithin now ahead a (a + exposure) / exposure else if now then 1 else 0) : exposed now ahead as
    advance _ ((t, l) : rest) a | t <= a = advance l rest a
    advance l cs _ = (l, cs)
    litWithin l cs a b = case cs of
      (t, next) : rest | t < b -> (if l then t - a else 0) + litWithin next rest t b
      _ -> if l then b - a else 0

-- | SplitMix64 draws in [0, 1).
uniforms :: Word64 -> [Double]
uniforms seed = map unit (drop 1 (iterate (+ 0x9e3779b97f4a7c15) seed))
  where
    unit s = fromIntegral (mix s `shiftR` 11) / 9007199254740992
    mix z0 =
      let z1 = (z0 `xor` (z0 `shiftR` 30)) * 0xbf58476d1ce4e5b9
          z2 = (z1 `xor` (z1 `shiftR` 27)) * 0x94d049bb133111eb
       in z2 `xor` (z2 `shiftR` 31)
