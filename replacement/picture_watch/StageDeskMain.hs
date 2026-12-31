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

piece :: String
piece = "0xf99ad0 0xf9c744\n"

-- | Stock's handlers that only its table of machine 20 enters.
retired :: [(Word32, String)]
retired = [(0xe1357c, "0xe1357c 0xe1399c\n"), (0xe139b0, "0xe139b0 0xe14268\n"), (0xe1557c, "0xe1557c 0xe15a3c\n"), (0xe16d34, "0xe16d34 0xe171ec\n"), (0xe17c58, "0xe17c58 0xe17f70\n"), (0xe195a0, "0xe195a0 0xe198b4\n"), (0xe1b410, "0xe1b410 0xe1bac4\n")]

-- | The notice function's first word, the receive call, and machine 20's handlers in stock's table.
entries :: [Word32]
entries =
  [ 0xdcb6c0, 0xe00aac, 0xe3bf34, 0xe3bf40, 0xe3bf44, 0xe3bf8c, 0xe3bf90, 0xe3bfa8, 0xe3bfd0, 0xe3bfd4, 0xe3bfdc, 0xe3bfec
  , 0xe3bff8, 0xe3bffc, 0xe3c004, 0xe3c010, 0xe3c024, 0xe3c028, 0xe3c02c, 0xe3c030, 0xe3c058, 0xe3c084, 0xe3c0a4, 0xe3c0a8
  , 0xe3c0ac, 0xe3bf4c, 0xe3bf50, 0xe3c014, 0xe3c018, 0xe3c060, 0xe3c06c ]

main :: IO ()
main = getArgs >>= \args -> case args of
  [image5Path, elfPath, bootPath, outPath] -> do
    image5 <- B.readFile image5Path
    elf <- B.readFile elfPath >>= checked . E.parseElf
    boot <- B.readFile bootPath
    let used = [row | (start, row) <- retired, any ((== start) . E.sectionAddress) (E.elfSections elf)]
    space <- checked (trapsOver [(image5Base, image5)] (concat used ++ piece))
    let stockWord at = B.take 4 (B.drop (fromIntegral (at - image5Base)) image5)
    placed <- checked (linkedInto elf ([Placed at (stockWord at) (stockWord at) | at <- entries] ++ space))
    changes <- checked (placeOver placed boot)
    B.writeFile outPath (applyChanges boot changes)
    putStrLn (show (length changes) ++ " words changed")
  _ -> die "usage: stage-desk IMAGE5 ELF BOOT OUT"
  where checked = either die pure
