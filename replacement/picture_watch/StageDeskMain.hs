-- | Places the picture watch in stock's FFBOOT for the emulator. Not for a camera: the piece is live code in stock, and
-- the desk links know neither the shutter's word nor the next name.
module Main (main) where

import qualified ArmElf as E
import qualified Data.ByteString as B
import Data.Word (Word32)
import Replacement.RootTask.InPlace (Placed (..), applyChanges, linkedInto, placeOver, trapsOver)
import System.Environment (getArgs)
import System.Exit (die)

image5Base :: Word32
image5Base = 0xbf1a00

-- | The receive call, the notice function's first word, and the piece.
piece :: String
piece = "0xf99ad0 0xf9c744\n"

entries :: [Word32]
entries = [0xdcb6c0, 0xe00aac]

main :: IO ()
main = getArgs >>= \args -> case args of
  [image5Path, elfPath, bootPath, outPath] -> do
    image5 <- B.readFile image5Path
    elf <- B.readFile elfPath >>= checked . E.parseElf
    boot <- B.readFile bootPath
    space <- checked (trapsOver [(image5Base, image5)] piece)
    let stockWord at = B.take 4 (B.drop (fromIntegral (at - image5Base)) image5)
    placed <- checked (linkedInto elf ([Placed at (stockWord at) (stockWord at) | at <- entries] ++ space))
    changes <- checked (placeOver placed boot)
    B.writeFile outPath (applyChanges boot changes)
    putStrLn (show (length changes) ++ " words changed")
  _ -> die "usage: stage-desk IMAGE5 ELF BOOT OUT"
  where checked = either die pure
