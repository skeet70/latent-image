-- | The pipeline controller's mode and number functions beside stock's; arguments as in `Replacement.NativeCohort`.
module Main (main) where

import Data.List (isInfixOf)
import Replacement.NativeCohort

main :: IO ()
main = compareCohort Suite
  { suiteName = "pipeline-controller-compare"
  , suiteCases = 50
  , suiteStock =
      [ ("mode-rows", Extent 0xed7d64 0xed8048), ("centring", Extent 0xedb0dc 0xedb0ec), ("centring-body", Extent 0xee81bc 0xee8240), ("numbers", Extent 0xee97f0 0xee9ff8), ("mode-cells", Extent 0xef4f00 0xef7900)
      , ("divide", Extent 0x89aa90 0x89cb00), ("word-divide", Extent 0x4d978 0x4da8c), ("copy", Extent 0x4357c 0x435ac) ]
  , suiteState = []
  , suiteOwned = isInfixOf "profile_geometry"
  , suiteImageEnd = 0xf40000
  }
