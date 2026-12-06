module Main (main) where

import Control.Monad (unless)
import Data.Bits (shiftR)
import Data.Word (Word32, Word8)
import Replacement.Saclac.Command17Provenance
import System.Exit (exitFailure)

check :: String -> Bool -> IO Bool
check name passed = do
  unless passed (putStrLn ("FAIL " ++ name))
  pure passed

bytes :: Word32 -> [Word8]
bytes value = [fromIntegral (value `shiftR` shift) | shift <- [0, 8, 16, 24]]

command17 :: [Word32] -> Seen
command17 = Received command17Operation . concatMap bytes

stores :: Integer -> Word32 -> [Seen]
stores cell value = zipWith Stored [cell ..] (bytes value)

-- | What a judge compares: a masked store is the same in every role, any other event is itself.
rendered :: Role -> [Seen] -> [Either Integer Seen]
rendered role events = zipWith render (masked role events) events
  where
    render True (Stored address _) = Left address
    render _ event = Right event

sameStreams :: [Seen] -> [Seen] -> Bool
sameStreams stock owned = rendered StockRole stock == rendered OwnedRole owned

vectors :: Word32
vectors = 0xe59ff018

main :: IO ()
main = do
  let nullSource = command17 ([0xdc2694, 0x2f, 0x2f] ++ replicate 7 vectors)
      reccont = command17 [0xdefa04, 0x2f, 0x2f, 0xdef72c, 0, 0, 0xdef700, 0, 0xdef6c4, 0xdefa30]
  results <- sequence
    [ check "a null-source word 8 stored by stock and cleared by owned compares equal" $
        sameStreams (nullSource : stores 0x9191b8 vectors) (nullSource : stores 0x9191b8 0)
    , check "the cleared sender's word 9 stored by stock and cleared by owned compares equal" $
        let cleared = command17 [0xdc26d4, 5, 5, 0, 0, 0, 0, 0, 0, 0x01e04c20]
         in sameStreams (cleared : stores 0x9191bc 0x01e04c20) (cleared : stores 0x9191bc 0)
    , check "a defined word that differs still differs" $
        not (sameStreams (reccont : stores 0x9191b0 0xdef700) (reccont : stores 0x9191b0 0))
    , check "a mark is consumed by its first store, so a later difference at the cell still differs" $
        not (sameStreams (nullSource : stores 0x9191b8 vectors ++ [Received 0x3b02 [1]] ++ stores 0x9191b8 7)
                         (nullSource : stores 0x9191b8 0 ++ [Received 0x3b02 [1]] ++ stores 0x9191b8 9))
    , check "a store at an undefined word's cell without a preceding Command17 is not masked" $
        not (sameStreams (stores 0x9191b8 vectors) (stores 0x9191b8 0))
    , check "a stock store that is not the message's undefined word is not masked" $
        not (sameStreams (nullSource : stores 0x9191b8 0x12345678) (nullSource : stores 0x9191b8 0))
    , check "the next Command17 replaces the marks of the one before" $
        not (sameStreams (nullSource : reccont : stores 0x9191b8 vectors) (nullSource : reccont : stores 0x9191b8 0))
    , check "an unknown sender marks nothing" $
        let unknown = command17 ([0xc17, 0x2f, 0x2f] ++ replicate 7 vectors)
         in not (sameStreams (unknown : stores 0x9191b8 vectors) (unknown : stores 0x9191b8 0))
    ]
  unless (and results) exitFailure
