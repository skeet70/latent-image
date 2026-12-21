-- | RowCensusRules on a synthetic image. Run by run-row-census-tests.sh.
module Main (main) where

import Control.Monad (unless)
import qualified Data.Map.Strict as M
import Data.Maybe (fromJust)
import Data.Word (Word32)
import RowCensusRules
import System.Exit (exitFailure)

-- movt r3, #4; str r1, [r2, r3]; ldr r0, [r2, #4]; add r3, r8, r3; then a data table at 0x1ff0.
image :: M.Map Word32 Word32
image = M.fromList [(0x1000, 0xe3403004), (0x1004, 0xe7821003), (0x1008, 0xe5920004), (0x100c, 0xe0883003), (0x2000, 0x00045db0)]

-- Whether a reference of KIND at SITE into ROW_KIND is a hazard under the dispositions file line LINE.
hazard :: String -> String -> Word32 -> Maybe String -> [Word32] -> Bool
hazard rowKind kind site line loaded =
  let disposed = fmap (snd . fromJust . parseDisposition) line
      holds = maybe False (citationHolds (`M.lookup` image) (`elem` loaded) kind site) . dispositionCitation
   in hazardOf rowKind "same-function-block" 0x45db0 (fmap (\d -> (d, holds d)) disposed)

main :: IO ()
main = do
  let cases =
        [ ("undisposed entry-interior formation", hazard "entry" "formation" 0x1000 Nothing [], True)
        , ("offset cited at the load/store using the formed register", hazard "entry" "formation" 0x1000 (Just "0x1000 0x45db0 offset 0x1004 str") [], False)
        , ("offset cited at an immediate-offset load", hazard "entry" "formation" 0x1000 (Just "0x1000 0x45db0 offset 0x1008 ldr") [], True)
        , ("offset cited before the formation", hazard "entry" "formation" 0x1004 (Just "0x1004 0x45db0 offset 0x1000 movt") [], True)
        , ("disposition naming no citation", hazard "entry" "formation" 0x1000 (Just "0x1000 0x45db0 constant") [], True)
        , ("base cited at the add of the formed register", hazard "entry" "formation" 0x1000 (Just "0x1000 0x45db0 base 0x100c add") [], False)
        , ("table word no pc-relative load reads", hazard "entry" "literal" 0x2000 (Just "0x2000 0x45db0 table 0x1ff0 sizes") [], False)
        , ("table word a pc-relative load reads", hazard "entry" "literal" 0x2000 (Just "0x2000 0x45db0 table 0x1ff0 sizes") [0x2000], True)
        , ("undisposed retired-interior reference", hazard "retired" "literal" 0x2000 Nothing [], True)
        , ("retired-interior reference disposed by name", hazard "retired" "literal" 0x2000 (Just "0x2000 0x45db0 data word") [], False)
        ]
      failures = [name | (name, got, want) <- cases, got /= want]
  mapM_ (putStrLn . ("FAIL " ++)) failures
  putStrLn (show (length cases - length failures) ++ "/" ++ show (length cases) ++ " cases hold")
  unless (null failures) exitFailure
