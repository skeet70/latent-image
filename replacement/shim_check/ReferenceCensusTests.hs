-- | The reference census on a synthetic loader: a pointer table into a slot area, a branch into it from code, and the
-- same branch word outside code, which names its own value.
module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.Bits (shiftR)
import Data.Word (Word32)
import Replacement.ShimCheck.ReferenceCensus
import System.Exit (exitFailure)

le :: Word32 -> B.ByteString
le w = B.pack [fromIntegral (w `shiftR` s) | s <- [0, 8, 16, 24]]

main :: IO ()
main = do
  let base = 0x40000
      -- 0x40000: two table words naming slots at 0x40020 and 0x40030; 0x40008: `b 0x40028` (0xea000006);
      -- 0x4000c: a word naming 0x40100, outside the area; 0x40020..0x40040: the slot area, whose own pointer is
      -- not counted.
      image = B.concat (map le [0x40020, 0x40030, 0xea000006, 0x40100] ++ replicate 4 (le 0) ++ map le [0x40024, 0, 0, 0, 0, 0, 0, 0])
      area = Extent 0x40040 0x40020 0x40040
      inCode at = at == 0x40008
      found = [(referenceKind r, referenceSite r, referenceTarget r) | r <- references inCode [(base, image)] [area]]
      outsideCode = [(referenceKind r, referenceTarget r) | r <- references (const False) [(base, image)] [area]]
      failures =
        [ "table and branch: " ++ show found
        | found /= [(Literal, 0x40000, 0x40020), (Literal, 0x40004, 0x40030), (Branch False, 0x40008, 0x40028)] ]
          ++ [ "a branch word outside code is a literal: " ++ show outsideCode
             | outsideCode /= [(Literal, 0x40020), (Literal, 0x40030)] ]
  mapM_ putStrLn failures
  unless (null failures) exitFailure
  putStrLn "reference census: 2 cases"
