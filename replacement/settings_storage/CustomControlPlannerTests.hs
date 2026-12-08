{-# LANGUAGE GHC2021 #-}
module CustomControlPlannerTests (main) where

import qualified CustomNative as Custom
import qualified CustomOracleMain as Driver
import FujiAF.Host (ensure)
import qualified Replacement.RecordStore.Cases as C

main :: IO ()
main = do
  let groups = Custom.customControlGroups (map (C.caseName . Custom.customName) Custom.customCases)
      omissions = [(Custom.customControlName control,function,witnesses)
                  | (control,witnesses) <- groups
                  , Custom.OmitFunction function <- [Custom.customControlArtifact control]]
      cohorts = Driver.customControlCohorts groups
  ensure (omissions ==
    [("refresh-omitted","settings_custom_refresh",["sequence-reload"])
    ,("correction-omitted","settings_custom_codec_check",["boot-corrected"])
    ,("defaults-omitted","settings_custom_defaults",["explicit-defaults-maximum"])])
    "ordinary custom omission controls must each plan their executed witness"
  ensure (cohorts ==
    [("custom-control-refresh-omitted",1)
    ,("custom-control-correction-omitted",1)
    ,("custom-control-defaults-omitted",1)
    ,("custom-control-accept-high-row-bits",42)
    ,("custom-control-drop-recovery",2)])
    "custom control plan omitted a cohort or changed the executed witness count"
  ensure (lookup Custom.DropRecovery groups == Just ["newer-rejected-recovery-output","recovery-boundary-probe"])
    "compiled recovery control must plan both distinct witnesses"
  mapM_ print cohorts
  putStrLn ("planned omission cases=" ++ show (sum [length witnesses | (_,_,witnesses) <- omissions])
    ++ "; all custom control cases=" ++ show (sum (map snd cohorts)))
