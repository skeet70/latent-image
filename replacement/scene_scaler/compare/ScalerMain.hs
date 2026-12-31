-- | The scene recognition's scaler beside stock's; arguments as in `Replacement.NativeCohort`. Stock's calls out enter the
-- probe's recorders.
module Main (main) where

import qualified ArmElf as E
import Control.Monad (forM)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.List (isInfixOf)
import Data.Word (Word32)
import Replacement.NativeCohort
import System.Directory (createDirectoryIfMissing, removeFile)
import System.Environment (getArgs, withArgs)
import System.FilePath (takeDirectory, (<.>))

callsOut :: [(Word32, String)]
callsOut =
  [ (0xda5f34, "restart"), (0x1054784, "convert"), (0xda5f14, "sum"), (0xda5f24, "filter"), (0xda608c, "start"), (0xda61d8, "finish"), (0xda5f4c, "stop") ]

-- | ldr pc, [pc, #-4]; the recorder's address.
jumpTo :: Word32 -> B.ByteString
jumpTo target = B.pack ([0x04, 0xf0, 0x1f, 0xe5] ++ [fromIntegral (target `shiftR` places) | places <- [0, 8, 16, 24]])

patch :: B.ByteString -> (Word32, B.ByteString) -> B.ByteString
patch bytes (at, new) = B.take (fromIntegral at) bytes <> new <> B.drop (fromIntegral at + B.length new) bytes

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  [runner, bootPath, probePath, faults, output] -> do
    boot <- B.readFile bootPath
    probe <- B.readFile probePath >>= either fail pure . E.parseElf
    jumps <- forM callsOut $ \(at, name) -> case [E.symbolValue s | s <- E.elfSymbols probe, E.symbolName s == "xm1_record_" ++ name] of
      [target] -> pure (at, jumpTo (fromIntegral target))
      _ -> fail ("no single recorder " ++ name)
    let patched = output <.> "ffboot"
    createDirectoryIfMissing True (takeDirectory output)
    B.writeFile patched (foldl patch boot jumps)
    withArgs [runner, patched, probePath, faults, output] (compareCohort suite)
    removeFile patched
  _ -> fail "usage: RUNNER STOCK_FFBOOT PROBE_ELF FAULTS OUTPUT"

suite :: Suite
suite = Suite
  { suiteName = "scene-scaler-compare"
  , suiteCases = 16
  , suiteStock =
      [ ("scaler", Extent 0xeef720 0xef0774), ("block-widths", Extent 0xef0774 0xef077c)
      , ("settings", Extent 0x69f8fc 0x69f920), ("setting-halfword", Extent 0x69fec8 0x69fef0), ("alias", Extent 0x740e24 0x740e3c)
      , ("copy", Extent 0x4357c 0x435ac), ("copy-memory", Extent 0x74213c 0x742154), ("fill", Extent 0x742154 0x742250)
      , ("divide", Extent 0x89aa90 0x89cb00), ("word-divide", Extent 0x4d978 0x4da8c), ("copy-and-fill-leaves", Extent 0x722000 0x722400) ]
      ++ [(name, Extent at (at + 8)) | (at, name) <- callsOut]
  , suiteState = [("state", Extent 0x169bb98 0x169bf08), ("settings-pointer", Extent 0x96ca50 0x96ca54)]
  , suiteOwned = isInfixOf "scene_scaler"
  , suiteImageEnd = 0x1055000
  }
