-- | The encoder's host scenarios as `witness-scenarios` writes them, FujiMod store logs, and the checks of decoded
-- frames against the encoder's own frames.
module Replacement.Witness.Scenario
  ( Scenario (..)
  , load
  , readStores
  , modelTick
  , values
  , noFalseWords
  , allFrames
  , missedFrames
  ) where

import Data.Aeson ((.:))
import qualified Data.Aeson as J
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.Types as J
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.List (isPrefixOf)
import Data.Word (Word32)
import Numeric (readHex)
import Replacement.Witness.Decode
import System.Exit (die)
import System.FilePath ((</>))

-- | The lamp stores (seconds, word), the frames the encoder sent, and W0's half-bit lengths in ticks.
data Scenario = Scenario {stores :: [(Double, Word32)], expected :: [[Word32]], calibration :: [Int]}

load :: FilePath -> String -> IO Scenario
load dir name = do
  st <- readStores (dir </> name ++ ".stores.jsonl")
  fs <- map (map hexWord . words) . lines <$> readFile (dir </> name ++ ".frames")
  cal <- map read . words <$> readFile (dir </> name ++ ".calibration")
  pure (Scenario st fs cal)
  where
    hexWord w = case readHex w of [(v, "")] -> v; _ -> error ("bad hex " ++ w)

-- | FujiMod's raw device-store log for `0xfff893c0`: one JSON object per line with hex "value" and "window"
-- [instr_lo, instr_hi, tick_lo, tick_hi], board ticks at 12 MHz.
readStores :: FilePath -> IO [(Double, Word32)]
readStores path = do
  text <- C.readFile path
  traverse row (filter (not . C.null) (C.lines text))
  where
    row line = either die pure (J.eitherDecode (L.fromStrict line) >>= J.parseEither store)
    store = J.withObject "store" $ \o -> do
      value <- hexWord =<< o .: K.fromString "value"
      window <- o .: K.fromString "window" :: J.Parser [Integer]
      case window of
        [_, _, tickLo, _] -> pure (fromIntegral tickLo / 12.0e6, value)
        _ -> fail "window is not four counts"
    hexWord :: String -> J.Parser Word32
    hexWord ('0' : 'x' : digits) | [(v, "")] <- readHex digits = pure v
    hexWord other = fail ("not a hex word: " ++ other)

-- | The host model's tick in seconds: 30000 counts at 2,996,400 counts a second (`model::COUNTS_PER_SECOND`).
modelTick :: Double
modelTick = 30000 / 2996400

values :: Frame -> [Word32]
values = map decodedValue . frameWords

-- | Every word of a stream or fault frame decoded with parity, and each such frame a prefix of an encoder frame. W0's
-- frames are checked by `calibrationOf`.
noFalseWords :: [[Word32]] -> [Frame] -> Bool
noFalseWords encoded decoded =
  all (\f -> all decodedParity (frameWords f) && any (values f `isPrefixOf`) encoded) [f | f <- decoded, frameKind f /= Calibration]

-- | Every encoder frame decoded whole, or, for the last, at least its words before the one in flight.
allFrames :: [[Word32]] -> [Frame] -> Bool
allFrames encoded decoded = missedFrames encoded decoded == 0

-- | Encoder frames not decoded as `allFrames` requires.
missedFrames :: [[Word32]] -> [Frame] -> Int
missedFrames encoded decoded = length (filter not (zipWith found [1 :: Int ..] encoded))
  where
    found index e = any (\f -> values f `isPrefixOf` e && length (values f) >= length e - (if index == length encoded then 1 else 0)) decoded
