-- | `primaryInterruptChanges` on a synthetic image: what it writes, and the parents and links it refuses.
module Main (main) where

import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.Word (Word32)
import Replacement.RootTask.DomainB (Changes (..), Linked (..))
import Replacement.RootTask.NandGuards (Change (..))
import Replacement.RootTask.PrimaryInterrupts (primaryInterruptChanges)
import System.Exit (exitFailure)

le :: Word32 -> B.ByteString
le word = B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]]

put :: B.ByteString -> (Word32, B.ByteString) -> B.ByteString
put image (at, bytes) = B.concat [B.take (fromIntegral at) image, bytes, B.drop (fromIntegral at + B.length bytes) image]

returns, pushes, callsOut :: B.ByteString
returns = le 0xe12fff1e
pushes = B.concat [le 0xe52de004, le 0xe49df004]
callsOut = B.concat [le 0xeb000000, returns]

-- | Its cache routines return at once.
stock :: B.ByteString
stock = foldl' put (B.replicate 0xdae0 0x5a) [(at, returns) | at <- [0x25c8, 0x25d0, 0x25d8, 0x25e0, 0x2644]]

parent :: B.ByteString
parent = foldl' put (B.replicate 0xb26000 0)
  [(0x40000, stock), (0x454f4, B.concat (replicate 16 (le 0xe7f000f0))), (0xb24f00, le 0x31424349)]

link :: [(Word32, B.ByteString)] -> Linked
link runs = Linked runs (map fst runs) (map fst runs)

placed :: Linked
placed = link [(0x42eb0, B.replicate 8 0x33), (0x454f4, B.replicate 4 0x44)]

main :: IO ()
main = do
  let changes = primaryInterruptChanges stock
      refused name image runs = (name, isLeft (changes image runs))
      checks =
        [ ("the runs and the page's first word are written", fmap (map changeAddress . changesMade) (changes parent placed) == Right [0x42eb0, 0x42eb4, 0x454f4, 0xb20f00])
        , refused "an image without KD4a" (put parent (0xb24f00, le 0)) placed
        , refused "a changed word under a run" (put parent (0x42eb4, le 0)) placed
        , refused "code where the link expects trap fill" (put parent (0x454f4, le 0)) placed
        , refused "a used counter page" (put parent (0xb20fbc, le 1)) placed
        , ("a cache switch that branches to a leaf is taken", not (isLeft (changes parent (link [(0x425c8, le 0xea000000)]))))
        , refused "a cache switch that pushes" parent (link [(0x425d8, pushes)])
        , refused "a cache switch that calls" parent (link [(0x425d8, callsOut)])
        , refused "an invalidate that pushes behind a branch" parent (link [(0x42644, le 0xea000000), (0x4264c, pushes)])
        , refused "a run outside loader A" parent (link [(0x4dadc, B.replicate 8 0)])
        , refused "two runs over one word" parent (link [(0x42eb0, B.replicate 8 0), (0x42eb4, B.replicate 4 0)]) ]
      bad = [name | (name, False) <- checks]
  mapM_ (putStrLn . ("failed: " ++)) bad
  unless (null bad) exitFailure
