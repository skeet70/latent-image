module Main (main) where

import Control.Monad (unless)
import qualified Data.Aeson as J
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Emulation.SchedulerPairPlan (planValue)
import qualified FujiAF.Host as H
import Replacement.RtosTaskRecords.System (systemPlans)
import qualified Replacement.RtosPlatform.Aggregate as A
import qualified Replacement.RtosPlatform.Artifact as F
import qualified Replacement.RtosPlatform.Retained as Retained
import qualified Replacement.RtosPlatform.Union as U
import System.Directory (doesPathExist)
import System.Environment (getArgs)

main :: IO ()
main = do
  allArguments<-getArgs
  let (bankElf,arguments)=case allArguments of
        "--bank-elf":path:rest->(Just path,rest)
        _->(Nothing,allArguments)
  case arguments of
    [carriers,binA,elfA,symA,disA,placeA,binB,elfB,symB,disB,placeB,bankSymbols,dat,loaderA,loaderB,image4,image5,image6,bankBody,candidate,stockOutput,ownedOutput]->do
      union<-either (H.failH . show) pure . U.parseUnion=<<B.readFile carriers
      ownedA<-ownedLinkAt elfA
      ownedB<-ownedLinkAt elfB
      either (H.failH . show) pure (F.admitOwnedLinks union ownedA ownedB)
      sourceDat<-B.readFile dat
      a<-B.readFile loaderA
      b<-B.readFile loaderB
      source<-either (H.failH . show) pure (F.canonicalSource sourceDat a b)
      placementsA<-spans placeA
      placementsB<-spans placeB
      linked<-F.Linked <$> B.readFile binA <*> B.readFile symA <*> B.readFile disA <*> pure placementsA <*> pure ownedA <*> B.readFile binB <*> B.readFile symB <*> B.readFile disB <*> pure placementsB <*> pure ownedB <*> B.readFile bankSymbols
      relocations<-traverse (\path->either H.failH pure . Retained.relocationSites=<<B.readFile path) bankElf
      images<-either (H.failH . show) pure =<< (F.pinRetainedImages <$> B.readFile image4 <*> B.readFile image5 <*> B.readFile image6 <*> B.readFile bankBody <*> pure relocations)
      candidateDat<-B.readFile candidate
      (stock,owned)<-either H.failH pure (systemPlans union source linked images candidateDat)
      present<-mapM doesPathExist [stockOutput,ownedOutput]
      unless (stockOutput/=ownedOutput && not (or present)) (H.failH "plan output exists or repeats")
      L.writeFile stockOutput (J.encode (planValue stock))
      L.writeFile ownedOutput (J.encode (planValue owned))
    _->H.failH "usage: task-records-system-plan [--bank-elf BANK_ELF] CARRIERS BIN_A ELF_A SYMBOLS_A DISASM_A PLACEMENT_A BIN_B ELF_B SYMBOLS_B DISASM_B PLACEMENT_B BANK_SYMBOLS CANONICAL_DAT LOADER_A LOADER_B STOCK_IMAGE4 STOCK_IMAGE5 STOCK_IMAGE6 BANK_BODY CANDIDATE_DAT NEW_STOCK_PLAN NEW_OWNED_PLAN"
 where
  spans path=map (\placement->(A.placementAddress placement,fromIntegral (A.placementBytes placement))) <$> (either H.failH pure . A.parsePlacements=<<B.readFile path)
  ownedLinkAt path=either H.failH pure . Retained.parseOwnedLink=<<B.readFile path
