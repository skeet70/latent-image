-- | The frame and exposure functions beside stock's; arguments as in `Replacement.NativeCohort`.
module Main (main) where

import Data.List (isInfixOf)
import Replacement.NativeCohort

main :: IO ()
main = compareCohort Suite
  { suiteName = "exposure-compare"
  , suiteCases = 10
  , suiteStock =
      [ ("exposure", Extent 0x10034b4 0x1007e44), ("limits", Extent 0x1009988 0x1009ce8), ("frames", Extent 0x101de8c 0x101e134), ("scans", Extent 0x1022f54 0x1022fe4)
      , ("mode-cells", Extent 0xef4f00 0xef7900), ("load-test", Extent 0x73abec 0x73ac0c), ("load-test-query", Extent 0x742054 0x742088), ("configuration", Extent 0x69f8fc 0x69f920)
      , ("divide", Extent 0x89aa90 0x89cb00), ("word-divide", Extent 0x4d978 0x4da8c) ]
  , suiteState = [("load-test-word", Extent 0x913000 0x914000), ("configuration-bank", Extent 0x96c000 0x96d000), ("sensor-words", Extent 0x16f8000 0x16f9000)]
  , suiteOwned = isInfixOf "12xm1_exposure"
  , suiteImageEnd = 0x1100000
  }
