module Main (main) where

import qualified ArmElf as E
import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (isInfixOf)
import Data.Word (Word32)
import Replacement.RootTask.AddressNames (Name (..), readLink)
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
      found words' = [(nameAt name, nameOf name) | name <- uncurry (strays []) (with words')]
  check "the place is not what the image took" (uncurry places (with []) == [(0xf00000, 0xf00008)])
  check "a pointer is not found" (found [(0x700000, 0xf00004)] == [(0x700000, 0xf00004)])
  check "a pointer by the uncached address is not found" (found [(0x700000, 0x40f00004)] == [(0x700000, 0xf00004)])
  check "a register pair is not found" (found [(0x700000, 0xe3003000), (0x700004, 0xe34030f0)] == [(0x700004, 0xf00000)])
  check "a branch is not found" (found [(0xefff00, 0xeb00003e)] == [(0xefff00, 0xf00000)])
  check "words that name no place are found" (null (found [(0x700000, 0xf00008), (0x700004, 0xeffffc), (0x700008, 0xf00002)]))
  let (parent, own) = (image [(0x700000, 0), (0xf00000, trap)], image [(0x700000, 0xf00000), (0xf00000, code)])
  check "the image's own entry is refused" (null (strays [] parent own))
  let one accepts = [Row (Between 0x700000 0x700004) accepts "test"]
      refused list links = uncurry (refusals list links) (with [(0x700000, 0xf00004)])
  check "an accepted word is refused" (null (refused (one (Only 0xf00004)) []) && null (refused (one Anything) []))
  check "a word with another value is accepted" (any ("0x700000 names 0xf00004" `isInfixOf`) (refused (one (Only 0xf00000)) []))
  let ours = readLink (E.Elf 0 [E.Section "s" 1 2 0x700000 0 4] [] [] (B.pack [4, 0, 0xf0, 0]))
      anywhere = [Row Linked (Only 0xf00004) "test"]
  check "a value accepted in owned links is refused there or accepted elsewhere" (null (refused anywhere [ours]) && length (refused anywhere []) == 1)
  check "a row for owned links is not read" (parseRows "linked\tlinked\t0x456a0\treason" == Right [Row Linked (Only 0x456a0) "reason"])
  check "a row without a reason is read" (isLeft (parseRows "0x1\t0x2\tany\t"))
  check "an empty range is read" (isLeft (parseRows "0x4\t0x4\tany\treason"))
