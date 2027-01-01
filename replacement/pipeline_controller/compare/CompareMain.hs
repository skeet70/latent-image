-- | The pipeline controller's mode and number functions beside stock's; arguments as in `Replacement.NativeCohort`.
module Main (main) where

import Data.List (isInfixOf)
import Replacement.NativeCohort

main :: IO ()
main = compareCohort Suite
  { suiteName = "pipeline-controller-compare"
  , suiteCases = 55
  , suiteStock =
      [ ("mode-rows", Extent 0xed7d64 0xed8048), ("centring", Extent 0xedb0dc 0xedb0ec), ("centring-body", Extent 0xee81bc 0xee8240), ("numbers", Extent 0xee97f0 0xee9ff8), ("area-list", Extent 0xeebb98 0xeec300), ("mode-cells", Extent 0xef4f00 0xef7900)
      , ("floats", Extent 0x893800 0x895200), ("divide", Extent 0x897aec 0x89cb00), ("zero", Extent 0x742000 0x742250), ("fill", Extent 0x721b04 0x72232c), ("word-divide", Extent 0x4d8fc 0x4da8c), ("copy", Extent 0x4357c 0x435ac) ]
  , suiteState = []
  , suiteOwned = isInfixOf "profile_geometry"
  , suiteImageEnd = 0xf40000
  }
