module Main (main) where

import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (isInfixOf)
import Data.Word (Word32)
import Replacement.RootTask.PlaceWords
import System.Environment (getArgs)

check :: String -> Bool -> IO ()
check name ok = unless ok (ioError (userError name))

-- | An image of zeros with the given words.
image :: [(Word32, Word32)] -> B.ByteString
image = go 0 
  where
    go from [] = B.replicate (0x1460000 - from) 0
    go from ((at, word) : rest) = B.concat [B.replicate (fromIntegral at - from) 0, B.pack [fromIntegral (word `shiftR` s) | s <- [0, 8, 16, 24]], go (fromIntegral at + 4) rest]

trap, code :: Word32
trap = 0xe7f0def0
code = 0xe12fff1e

main :: IO ()
main = do
  [path] <- getArgs
  rows <- readFile path >>= either fail pure . parseRows
  check "the list has no rows" (not (null rows))
  -- 0xf00000 and 0xf00004 are a place, 0xf00008 stays a trap.
  let with words' = (image (words' ++ [(0xf00000, trap), (0xf00004, trap), (0xf00008, trap)]), image (words' ++ [(0xf00000, code), (0xf00004, code), (0xf00008, trap)]))
      found words' = uncurry (strays []) (with words')
  check "the place is not what the image took" (uncurry places (with []) == [(0xf00000, 0xf00008)])
  check "a pointer is not found" (found [(0x700000, 0xf00004)] == [(0x700000, 0xf00004)])
  check "a pointer by the uncached address is not found" (found [(0x700000, 0x40f00004)] == [(0x700000, 0xf00004)])
  check "a register pair is not found" (found [(0x700000, 0xe3003000), (0x700004, 0xe34030f0)] == [(0x700004, 0xf00000)])
  check "a branch is not found" (found [(0xefff00, 0xeb00003e)] == [(0xefff00, 0xf00000)])
  check "words that name no place are found" (null (found [(0x700000, 0xf00008), (0x700004, 0xeffffc), (0x700008, 0xf00002)]))
  let (parent, own) = (image [(0x700000, 0), (0xf00000, trap)], image [(0x700000, 0xf00000), (0xf00000, code)])
  check "the image's own entry is refused" (null (strays [] parent own))
  let accepted accepts = [Row 0x700000 0x700004 accepts "test"]
      refused list = uncurry (refusals list) (with [(0x700000, 0xf00004)])
  check "an accepted word is refused" (null (refused (accepted (Only 0xf00004))) && null (refused (accepted Anything)))
  check "a word with another value is accepted" (any ("0x700000 names 0xf00004" `isInfixOf`) (refused (accepted (Only 0xf00000))))
  let ours = [Row 0xb00000 0xb00100 ThumbCode "ours"]
      inOurs words' = uncurry (strays ours) (with words')
  -- ldr r0, [pc, #4] and a branch; then an instruction pair that reads as an address, and the constant.
  check "a loaded constant is not found" (inOurs [(0xb00000, 0xe0014801), (0xb00004, 0xf00000), (0xb00008, 0xf00004)] == [(0xb00008, 0xf00004)])
  -- movw r1, #4; movt r1, #0xf0
  check "a T32 pair is not found" (inOurs [(0xb00000, 0x0104f240), (0xb00004, 0x01f0f2c0)] == [(0xb00004, 0xf00004)])
  check "a T32 pair of two registers is found" (null (inOurs [(0xb00000, 0x0104f240), (0xb00004, 0x02f0f2c0)]))
  -- Words of a composed image: a row of stock's table at 0x7cfb14, and code of the owned Root.
  let table = image [(0x7cfb0c, 0x00c80001), (0x7cfb10, 0x00005500), (0x7cfb14, 0x006d6c88)]
      root = image [(0xb6e4d0, 0x465a9500), (0xb6e4d4, 0x1d3047c8), (0xb6e4d8, 0x011cf10b), (0xb6e4dc, 0x90a0f8df), (0xb6e4e0, 0x006ce890), (0xb6e4e4, 0xc16c2000), (0xb6e580, 0x006d4900)]
      inRoot = names [Row 0xb3e000 0xbd14a0 ThumbCode "Root"] root
  check "the row of stock's table is not found" ((0x7cfb14, 0x6d6c88) `elem` names [] table)
  check "an instruction of the owned Root is found" (0xb6e4e0 `notElem` map fst inRoot)
  check "the constant that `ldr.w` takes is not found" ((0xb6e580, 0x6d4900) `elem` inRoot)
  check "a row without a reason is read" (isLeft (parseRows "0x1\t0x2\tany\t"))
  check "an empty range is read" (isLeft (parseRows "0x4\t0x4\tany\treason"))
