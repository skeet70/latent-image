-- | Root's lens limits and curve positions beside stock's `0x749430`, `0x7492ac`, `0x749e98`, `0x749fac`, `0x74ab14` and
-- `0x74c568`; arguments as in `Replacement.NativeCohort`.
module Main (main) where

import Data.List (isInfixOf)
import Replacement.NativeCohort

main :: IO ()
main = compareCohort Suite
  { suiteName = "limits-compare"
  , suiteCases = 18
  , suiteStock =
      [ ("limits", Extent 0x740000 0x760000), ("configuration", Extent 0x69f8fc 0x6a0028), ("tables", Extent 0x774000 0x776000)
      , ("keys", Extent 0x818000 0x81a000), ("divide", Extent 0x89aa90 0x89cb00), ("word-divide", Extent 0x4d978 0x4da8c), ("copy", Extent 0x4357c 0x435b0)
      , ("power", Extent 0x893c00 0x89aa90), ("power-table", Extent 0x840000 0x840400) ]
  , suiteState = [("configuration-bank", Extent 0x96c000 0x96d000), ("low-settings", Extent 0x2000000 0x2010000), ("settings", Extent 0x23e0000 0x23f6000)
      , ("curves", Extent 0x40a6c000 0x40a73000)]
  , suiteOwned = \name -> any (`isInfixOf` name) ["saclac_config", "search_bindings", "calibration_inputs", "xm1_owned"]
  , suiteImageEnd = 0x1100000
  }
