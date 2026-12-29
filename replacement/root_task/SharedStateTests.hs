module Main (main) where

import Control.Monad (forM_, unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Word (Word32)
import Replacement.RootTask.SharedState
import System.Exit (exitFailure)

image :: [Word32] -> B.ByteString
image = B.pack . concatMap (\w -> [fromIntegral (w `shiftR` s) | s <- [0, 8, 16, 24]])

-- | A unit at 0x1000 whose function stores a halfword at 0x1600000 + `offset` in a register, and code at 0x3000 that calls
-- the reader of 0x1600090.
stock :: Word32 -> Code
stock offset = code
  [ (0x1000, image [0xe92d4010, 0xe3004000, 0xe3404160, 0xe3a03000 + offset, 0xe18400b3, 0xe8bd8010])
  , (0x3000, image [0xe92d4000, 0xeb000000, 0xe8bd8000, 0xe92d4010, 0xe3004000, 0xe3404160, 0xe1d409b0, 0xe8bd8010]) ] []

unit :: Boundary
unit = Boundary 0x1000 0x2000 [] (0, 0)

names :: [Word32] -> Named
names values = named (image values) ""

main :: IO ()
main = do
  let shared = sharedWords (stock 0x90) unit (names [])
      rule text = either error id (parseRulings ("from\tto\tkind\truling\treason\n" ++ text))
      problems rulings held = length (violations (rule rulings) (names held) shared)
      maintained = "0x1600090\t0x1600090\tA\tmaintained\ttest\n"
      cases =
        [ ("a retired store with its offset in a register is shared with a live load", shared == [Shared 0x1600090 RetiredToLive [0x1000] [0x300c]])
        , ("a store elsewhere is not shared", null (sharedWords (stock 0x40) unit (names [])))
        , ("a function the replacement calls is not retired", null (sharedWords (stock 0x90) unit (names [0x1000])))
        , ("a shared word needs a ruling", problems "" [0x1600090] == 1)
        , ("a maintained word the image names passes", problems maintained [0x1600090] == 0)
        , ("a maintained word the image does not name is refused", problems maintained [0x1600000] == 1)
        , ("a word of the other direction is not covered", problems "0x1600090\t0x1600090\tB\tread in place\ttest\n" [0x1600090] == 1)
        , ("a ruling on no shared word is refused", problems (maintained ++ "0x1700000\t0x1700000\tA\tnot needed\ttest\n") [0x1600090] == 1) ]
      failed = [name | (name, False) <- cases]
  forM_ failed (putStrLn . ("FAILED: " ++))
  unless (null failed) exitFailure
