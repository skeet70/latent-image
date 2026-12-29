-- | Readings a guarded image can leave, and ones it cannot.
module Main (main) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.Bits (shiftL, shiftR, (.|.))
import Data.Either (isLeft)
import Data.Word (Word32)
import Replacement.RootTask.GuardWindows
import System.Exit (exitFailure)

words32 :: [Word32] -> B.ByteString
words32 values = B.pack [fromIntegral (value `shiftR` s) | value <- values, s <- [0, 8, 16, 24]]

-- | Requests by index on both cores, the last-refusal words, and core 0's records.
reading :: [(Int, Word32)] -> [(Int, Word32)] -> (Word32, Word32) -> [[Word32]] -> [B.ByteString]
reading core0 core1 (entry, final) records =
  [ counts core0, counts core1, words32 [entry, final]
  , B.take 240 (words32 ([fromIntegral (length records), 0, 0, 0] ++ concat records) <> B.replicate 240 0), B.replicate 240 0 ]
  where counts rows = words32 [maybe 0 id (lookup index rows) | index <- [0 .. 19]]

main :: IO ()
main = do
  let healthy = reading [(17, 3), (19, 2)] [] (0, 0) [[5, 1 `shiftL` 16 .|. 0x395, 0x6a59b8, caller] | caller <- [0xaca514, 0x6a5b34, 0x69d0c0]]
      final count caller = count `shiftL` 24 .|. caller `shiftR` 2
      checks =
        [ ("three admitted requests are no refusal", fmap (\r -> (refusedCount r, refusedBackup r, lastRefusal r, map callRefused (recordedCalls r))) (readGuards healthy)
            == Right (Exactly 0, Exactly 0, Nothing, [Nothing, Nothing, Nothing]))
        , ("a refused backup write beside admitted ones", fmap (\r -> (refusedNand r, refusedBackup r)) (readGuards (reading [(17, 4)] [] (18 `shiftL` 24 .|. 0xd, final 1 0x6a5f70) []))
            == Right (0, Exactly 1))
        , ("NAND refusals on both cores", fmap refusedCount (readGuards (reading [(16, 1), (14, 64), (17, 3)] [(12, 2)] (15 `shiftL` 24, final 67 0x6fc4ac) [])) == Right (Exactly 67))
        , ("a stopped count is a lower bound", fmap refusedCount (readGuards (reading [(14, 300), (17, 3)] [] (15 `shiftL` 24, final 255 0x6fc4ac) [])) == Right (AtLeast 300))
        , ("a refusal the counters do not hold", isLeft (readGuards (reading [] [] (18 `shiftL` 24, final 1 0x6a5f70) [])))
        , ("a NAND request the last-refusal count misses", isLeft (readGuards (reading [(5, 1)] [] (0, 0) [])))
        , ("a missing window", isLeft (readGuards (drop 1 healthy)))
        , ("a short window", isLeft (readGuards (B.take 76 (B.replicate 80 0) : drop 1 healthy))) ]
  forM_ [name | (name, False) <- checks] $ \name -> putStrLn ("FAIL " ++ name)
  unless (all snd checks) exitFailure
