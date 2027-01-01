-- | Root's radial calls beside stock's `0xedc2f0`; arguments as in `Replacement.NativeCohort`.
module Main (main) where

import Data.List (isInfixOf)
import Replacement.NativeCohort

main :: IO ()
main = compareCohort Suite
  { suiteName = "radial-compare"
  , suiteCases = 1
  , suiteStock =
      [ ("geometry", Extent 0xed7d00 0xede9f0), ("radial", Extent 0x6e30c4 0x6e3b38), ("profiles", Extent 0xef4f00 0xef7900)
      , ("configuration", Extent 0x69f8fc 0x6a0028), ("divide", Extent 0x89aa90 0x89cb00), ("word-divide", Extent 0x4d978 0x4da8c) ]
  , suiteState = [("configuration-bank", Extent 0x96c000 0x96d000), ("geometry-state", Extent 0x1698000 0x169d000)
      , ("refit-word", Extent 0x2018000 0x2019000), ("coefficients", Extent 0x2403000 0x2404000)]
  , suiteOwned = isInfixOf "radial"
  , suiteImageEnd = 0x1100000
  }
