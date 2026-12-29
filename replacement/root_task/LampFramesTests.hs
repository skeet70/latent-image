-- | `lampFrames` on synthetic images: a terminal without the step, one with it and the helper check, and the refusals.
module Main (main) where

import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (sortOn)
import Data.Word (Word32)
import Replacement.RootTask.LampFrames
import qualified Replacement.Witness.HeldLoops as Table
import System.Exit (exitFailure)

image :: [(Word32, Word32)] -> B.ByteString
image = B.concat . go 0 . sortOn fst
  where
    go at [] = [B.replicate (0x1040000 - at) 0]
    go at ((address, word) : rest) = B.replicate (fromIntegral address - at) 0 : B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]] : go (fromIntegral address + 4) rest

main :: IO ()
main = do
  let block flags = [(0xb20600, 0x314e5457), (0xb2060c, flags)] ++ [(loop, 0xeafffffe) | loop <- concatMap Table.heldLoops [minBound .. maxBound]]
      svc = 0xef57544e
      plain = [(0xb256b8, 0xe3a0000f), (0xb256bc, 0xe3a01001), (0xb256c0, svc)]
      armed = [(0xb257bc, 0xe3a0000f), (0xb257c0, svc)]
      firstWord = either (const "") (hex8 . terminalCode)
      kd1 = lampFrames (image (block 7 ++ plain))
      rt1 = lampFrames (image (block 15 ++ armed ++ [(0x71fe7c, 0xea10225f)]))
      checks =
        [ ("KD1's terminal", kd1 == Right (LampFrames 0xb256c4 1 False Nothing) && firstWord kd1 == "000bca00")
        , ("RT1's terminal and check", rt1 == Right (LampFrames 0xb257c4 2 True Nothing) && firstWord rt1 == "0013ca00")
        , ("another unit's panic is no terminal", isLeft (lampFrames (image (block 7 ++ [(0xb256bc, 0xe3a00010), (0xb256c0, svc)]))))
        , ("two terminals are refused", isLeft (lampFrames (image (block 7 ++ plain ++ armed))))
        , ("an image without the witness is refused", isLeft (lampFrames (image plain))) ]
      failures = [name | (name, False) <- checks]
  mapM_ (putStrLn . ("FAIL " ++)) failures
  unless (null failures) exitFailure
  putStrLn ("lamp frames: " ++ show (length checks) ++ " cases")
