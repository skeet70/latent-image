module Main (main) where

import Control.Monad (forM_, unless)
import Data.Bits (shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.Word (Word32)
import Replacement.RootTask.KernelNumbers
import Replacement.RootTask.NandGuards (Change (..), wordAt)
import System.Environment (getArgs)
import System.Exit (exitFailure)

image :: [(Word32, Word32)] -> B.ByteString
image placed = B.concat [maybe (B.replicate 4 0) bytes (lookup at placed) | at <- [0, 4 .. 0x1ffc]]
  where bytes w = B.pack [fromIntegral (w `shiftR` s) | s <- [0, 8, 16, 24]]

-- | `bl` at an address of the small image to a creator.
call :: Word32 -> Word32 -> Word32
call from to = 0xeb000000 .|. (to - from - 8) `shiftR` 2 .&. 0xffffff

-- | A unit at 0x1000 that creates a task from the descriptor at 0x1100.
creating :: Word32 -> [(Word32, Word32)]
creating n = [(0x1000, 0xe59f0008), (0x1004, call 0x1004 0x725dd8), (0x1010, 0x1100), (0x1100, n)]

-- | The same through a register, with the queue's number as a constant.
queueing :: Word32 -> [(Word32, Word32)]
queueing n = [(0x1000, 0xe3a00000 .|. n), (0x1004, 0xe3043cdc), (0x1008, 0xe3403072), (0x100c, 0xe12fff33)]

found :: [(Word32, Word32)] -> [Creation]
found placed = creations (image placed) [Change at 0 (wordAt (image placed) at) | (at, _) <- placed]

main :: IO ()
main = do
  [table] <- getArgs
  text <- readFile table
  let rows = either error id (parseRows text)
      ours n replaces = Row n "ours" (Ours "report" replaces)
      stock = [row | row@(Row _ _ (Stock _)) <- rows]
      refused extra placed = not (null (refusals (stock ++ extra) "report" (found placed)))
      checks =
        [ ("the committed table has a clash", null (clashes rows))
        , ("the number of stock's movie resizer is free", refused [ours 49 Nothing] (creating 49))
        , ("a free number is refused", not (refused [ours 84 Nothing] (creating 84)))
        , ("a replaced creator is refused", not (refused [ours 49 (Just 0x105430c)] (creating 49)))
        , ("another creator is taken for the replaced one", refused [ours 49 (Just 0xf49464)] (creating 49))
        , ("a creation without a row passes", refused [] (creating 84))
        , ("a creation under another number than its row's passes", refused [ours 84 Nothing] (creating 49))
        , ("a queue created through a register passes without a row", refused [] (queueing 84))
        , ("a queue's number is not read", map passes (found (queueing 84)) == [Just 84])
        , ("an older constant is taken for a queue's number from memory", map passes (found [(0x1000, 0xe3a00030), (0x1004, 0xe5970000), (0x1008, call 0x1008 0x724cdc)]) == [Nothing])
        , ("a descriptor whose number the words do not say passes", refused [ours 84 Nothing] (creating 0))
        , ("a task from the allocator passes", refused [ours 84 Nothing] [(0x1000, 0xe3a00000), (0x1004, call 0x1004 0x728804)])
        , ("an image that creates nothing is refused", not (refused [] [(0x1000, 0xe12fff1e)]))
        , ("a row without a creator address is read", isLeft (parseRows "1\tui\t6\t0xc00\tstock\t-"))
        , ("two of our units share a number", not (null (clashes [ours 84 Nothing, Row 84 "other" (Ours "another" Nothing)]))) ]
      failed = [what | (what, passed) <- checks, not passed]
  forM_ failed putStrLn
  unless (null failed) exitFailure
