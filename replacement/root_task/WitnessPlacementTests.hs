-- | `checkWitnessPatches` on a synthetic FFBOOT: loader A with a slot table and K2's "blocks" run filled with the trap,
-- loader B's K1 timer extent filled likewise.
module Main (main) where

import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.Word (Word32)
import Replacement.RootTask.WitnessPlacement
import System.Exit (exitFailure)

le :: Word32 -> B.ByteString
le w = B.pack [fromIntegral (w `shiftR` s) | s <- [0, 8, 16, 24]]

-- | `base` with `words` written at `at`.
write :: Word32 -> [Word32] -> B.ByteString -> B.ByteString
write at ws bytes = B.take (fromIntegral at) bytes <> B.concat (map le ws) <> B.drop (fromIntegral at + 4 * length ws) bytes

parent :: B.ByteString
parent =
  let blank = B.replicate 0xd5000 0
      fill (low, high) = write low (replicate (fromIntegral (high - low) `div` 4) trapFill)
   in -- A slot table at 0x40380 naming slots 0x40300 and 0x40310.
      write 0x40380 [0x40300, 0x40310] (foldr fill blank witnessRetiredRuns)

code :: Int -> B.ByteString
code n = B.concat (replicate n (le 0xe1a00000))

main :: IO ()
main = do
  let placed = [(0x4b41c, code 6), (0x4b484, code 11), (0xd4c48, code 4)]
      failures =
        [ "occupied is not exactly the placed bytes: " ++ show other
        | other@(Right spans) <- [checkWitnessPatches parent placed]
        , spans /= [(0x4b41c, 0x4b434), (0x4b484, 0x4b4b0), (0xd4c48, 0xd4c58)] ]
          ++ [ "a stock-code patch occupies nothing: " ++ show other
             | let other = checkWitnessPatches parent [(0x40b58, code 1), (0x4b41c, code 2)], other /= Right [(0x4b41c, 0x4b424)] ]
          ++ [ "a retired-fill patch over a non-trap word is refused"
             | not (isLeft (checkWitnessPatches (write 0x4b420 [0] parent) [(0x4b41c, code 2)])) ]
          ++ [ "a patch a slot pointer addresses past its first word is refused"
             | not (isLeft (checkWitnessPatches parent [(0x402fc, code 6)])) ]
          ++ [ "a pointer to the patch's first word is its entry"
             | checkWitnessPatches parent [(0x40300, code 1)] /= Right [] ]
          ++ [ "every result covers only placed bytes"
             | patches <- [[(0x4b41c, code n)] | n <- [1 .. 8]]
             , Right spans <- [checkWitnessPatches parent patches]
             , sum [high - low | (low, high) <- spans] /= sum [fromIntegral (B.length bytes) | (_, bytes) <- patches] ]
  mapM_ putStrLn failures
  unless (null failures) exitFailure
  putStrLn "witness placement: 6 cases"
