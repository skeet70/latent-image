-- | The scene recognition's scaler beside stock's; arguments as in `Replacement.NativeCohort`. The converter's start 0xda5f34
-- only counts its calls here.
module Main (main) where

import qualified Data.ByteString as B
import Data.List (isInfixOf)
import Replacement.NativeCohort
import System.Directory (createDirectoryIfMissing, removeFile)
import System.Environment (getArgs, withArgs)
import System.FilePath (takeDirectory, (<.>))

converterStart, calls :: Int
converterStart = 0xda5f34
calls = 0x16a0000

-- | ldr r1, [pc, #12]; ldr r0, [r1]; add r0, r0, #1; str r0, [r1]; bx lr; the counter's address.
countCall :: B.ByteString
countCall = B.pack
  [ 0x0c, 0x10, 0x9f, 0xe5, 0x00, 0x00, 0x91, 0xe5, 0x01, 0x00, 0x80, 0xe2, 0x00, 0x00, 0x81, 0xe5, 0x1e, 0xff, 0x2f, 0xe1
  , 0x00, 0x00, fromIntegral (calls `div` 0x10000), fromIntegral (calls `div` 0x1000000) ]

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  [runner, bootPath, probe, faults, output] -> do
    boot <- B.readFile bootPath
    let patched = output <.> "ffboot"
    createDirectoryIfMissing True (takeDirectory output)
    B.writeFile patched (B.take converterStart boot <> countCall <> B.drop (converterStart + B.length countCall) boot)
    withArgs [runner, patched, probe, faults, output] (compareCohort suite)
    removeFile patched
  _ -> fail "usage: RUNNER STOCK_FFBOOT PROBE_ELF FAULTS OUTPUT"

suite :: Suite
suite = Suite
  { suiteName = "scene-scaler-compare"
  , suiteCases = 16
  , suiteStock =
      [ ("scaler", Extent 0xeef8e8 0xef03b8), ("block-widths", Extent 0xef0774 0xef077c), ("converter-start", Extent 0xda5f34 0xda5f4c)
      , ("settings", Extent 0x69f8fc 0x69f920), ("setting-halfword", Extent 0x69fec8 0x69fef0), ("alias", Extent 0x740e24 0x740e3c)
      , ("copy", Extent 0x4357c 0x435ac), ("copy-memory", Extent 0x74213c 0x742154), ("fill", Extent 0x742154 0x742250)
      , ("divide", Extent 0x89aa90 0x89cb00), ("word-divide", Extent 0x4d978 0x4da8c), ("copy-and-fill-leaves", Extent 0x722000 0x722400) ]
  , suiteState = [("state", Extent 0x169bb98 0x169bf08), ("settings-pointer", Extent 0x96ca50 0x96ca54), ("calls", Extent 0x16a0000 0x16a0004)]
  , suiteOwned = isInfixOf "scene_scaler"
  , suiteImageEnd = 0xf40000
  }
